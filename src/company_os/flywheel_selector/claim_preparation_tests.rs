use super::tests::{bead_evidence_request, claim_request, direct_claim_request, selection_request};
use super::*;

#[sqlx::test(migrations = "./migrations")]
async fn selected_claim_reenters_admission_and_prepares_one_outbox_intent(pool: PgPool) {
    use crate::company_os::bead_correlation::link_bead_to_task;
    use crate::company_os::work_package_governance::hash_principal_token;

    let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('flywheel-claim-handoff','Flywheel Claim Handoff') RETURNING id",
        ).fetch_one(&pool).await.unwrap();
    sqlx::query("INSERT INTO company_autonomy_policies(company_id,max_concurrent_runs,daily_budget_usd) VALUES($1,2,10)")
            .bind(company_id).execute(&pool).await.unwrap();
    let agent_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,status,budget_monthly_cents) VALUES($1,'Worker-A','active',1000) RETURNING id",
        ).bind(company_id).fetch_one(&pool).await.unwrap();
    let token = "hsmp_flywheel_claim_worker";
    sqlx::query("INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,'Worker-A',$2,'test','company_agent',$3)")
            .bind(company_id).bind(hash_principal_token(token)).bind(agent_id).execute(&pool).await.unwrap();
    let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number,owner_persona) VALUES($1,'Ready','open',1,'Worker-A') RETURNING id",
        ).bind(company_id).fetch_one(&pool).await.unwrap();
    link_bead_to_task(
        &pool,
        company_id,
        "hsm-claim-handoff",
        task_id,
        "test",
        "owner",
    )
    .await
    .unwrap();
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-flywheel-claim-handoff"),
        Some(pool.clone()),
    );
    let now = Utc::now();
    let (evidence_status, evidence) = bead_evidence_request(
        state.clone(),
        company_id,
        json!({
            "bead_id":"hsm-claim-handoff",
            "task_id":task_id,
            "captured_at":now,
            "expires_at":now + chrono::Duration::hours(1),
            "gate_summary":{"all_required_passed":true,"critical":0,"bv_drift":"pass"},
            "capacity_summary":{"agents":2,"estimated_days":1.0},
            "source_revision":"beads-history:claim-ready"
        }),
        true,
    )
    .await;
    assert_eq!(evidence_status, StatusCode::CREATED, "{evidence}");
    let (selection_status, selection) = selection_request(
        state.clone(),
        company_id,
        json!({"task_id":task_id,"agent_ref":"worker-a","idempotency_key":"selection-claim-1"}),
    )
    .await;
    assert_eq!(selection_status, StatusCode::OK, "{selection}");
    assert_eq!(selection["recommendation"]["agent_ref"], "Worker-A");
    let decision_id: Uuid = serde_json::from_value(selection["decision_id"].clone()).unwrap();

    link_bead_to_task(
        &pool,
        company_id,
        "hsm-claim-handoff-later",
        task_id,
        "test",
        "owner",
    )
    .await
    .unwrap();
    let later = Utc::now();
    let (later_status, later_evidence) = bead_evidence_request(
        state.clone(),
        company_id,
        json!({
            "bead_id":"hsm-claim-handoff-later",
            "task_id":task_id,
            "captured_at":later,
            "expires_at":later + chrono::Duration::hours(1),
            "gate_summary":{"all_required_passed":true,"critical":0},
            "capacity_summary":{"agents":2},
            "source_revision":"beads-history:linked-after-decision"
        }),
        true,
    )
    .await;
    assert_eq!(later_status, StatusCode::CREATED, "{later_evidence}");

    let (anonymous, _) = claim_request(
        state.clone(),
        company_id,
        decision_id,
        "claim-handoff-1",
        None,
    )
    .await;
    assert_eq!(anonymous, StatusCode::UNAUTHORIZED);

    let first_state = state.clone();
    let second_state = state.clone();
    let (first, second) = tokio::join!(
        claim_request(
            first_state,
            company_id,
            decision_id,
            "claim-handoff-1",
            Some(token)
        ),
        claim_request(
            second_state,
            company_id,
            decision_id,
            "claim-handoff-1",
            Some(token)
        ),
    );
    let statuses = [first.0, second.0];
    assert!(statuses.contains(&StatusCode::CREATED));
    assert!(statuses.contains(&StatusCode::OK));
    assert_eq!(first.1["operation"]["id"], second.1["operation"]["id"]);
    assert_eq!(first.1["task_mutated"], false);
    let task_state: String = sqlx::query_scalar("SELECT state FROM tasks WHERE id=$1")
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(task_state, "open", "outbox intent is not task authority");
    let operation_count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_bead_outbox_operations WHERE company_id=$1 AND bead_id='hsm-claim-handoff'",
        ).bind(company_id).fetch_one(&pool).await.unwrap();
    let later_operation_count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_bead_outbox_operations WHERE company_id=$1 AND bead_id='hsm-claim-handoff-later'",
        ).bind(company_id).fetch_one(&pool).await.unwrap();
    let handoff_count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_flywheel_claim_handoffs WHERE company_id=$1 AND decision_id=$2",
        ).bind(company_id).bind(decision_id).fetch_one(&pool).await.unwrap();
    assert_eq!(operation_count, 1);
    assert_eq!(later_operation_count, 0);
    assert_eq!(handoff_count, 1);

    let (conflict, _) = claim_request(
        state,
        company_id,
        decision_id,
        "different-claim-key",
        Some(token),
    )
    .await;
    assert_eq!(conflict, StatusCode::CONFLICT);

    let superseded_task: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number,owner_persona) VALUES($1,'Superseded evidence','open',2,'worker-a') RETURNING id",
        ).bind(company_id).fetch_one(&pool).await.unwrap();
    link_bead_to_task(
        &pool,
        company_id,
        "hsm-claim-superseded",
        superseded_task,
        "test",
        "owner",
    )
    .await
    .unwrap();
    let evidence_time = Utc::now();
    let (current_status, current_body) = bead_evidence_request(
        ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-flywheel-claim-handoff"),
            Some(pool.clone()),
        ),
        company_id,
        json!({
            "bead_id":"hsm-claim-superseded","task_id":superseded_task,
            "captured_at":evidence_time,"expires_at":evidence_time + chrono::Duration::hours(1),
            "gate_summary":{"all_required_passed":true,"critical":0},
            "capacity_summary":{"agents":2},"source_revision":"supersession:old"
        }),
        true,
    )
    .await;
    assert_eq!(current_status, StatusCode::CREATED, "{current_body}");
    let superseded_state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-flywheel-claim-handoff"),
        Some(pool.clone()),
    );
    let (superseded_selection_status, superseded_selection) = selection_request(
            superseded_state.clone(), company_id,
            json!({"task_id":superseded_task,"agent_ref":"worker-a","idempotency_key":"selection-superseded"}),
        ).await;
    assert_eq!(
        superseded_selection_status,
        StatusCode::OK,
        "{superseded_selection}"
    );
    let superseded_decision: Uuid =
        serde_json::from_value(superseded_selection["decision_id"].clone()).unwrap();
    let newer_time = Utc::now();
    let (newer_status, newer_body) = bead_evidence_request(
        superseded_state.clone(),
        company_id,
        json!({
            "bead_id":"hsm-claim-superseded","task_id":superseded_task,
            "captured_at":newer_time,"expires_at":newer_time + chrono::Duration::hours(1),
            "gate_summary":{"all_required_passed":false,"critical":1},
            "capacity_summary":{"agents":2},"source_revision":"supersession:new"
        }),
        true,
    )
    .await;
    assert_eq!(newer_status, StatusCode::CREATED, "{newer_body}");
    let (superseded_claim, superseded_body) = claim_request(
        superseded_state,
        company_id,
        superseded_decision,
        "superseded-claim",
        Some(token),
    )
    .await;
    assert_eq!(superseded_claim, StatusCode::CONFLICT);
    assert_eq!(superseded_body["reason"], "beads_evidence_superseded");

    let stale_task: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number,owner_persona) VALUES($1,'Stale evidence','open',3,'worker-a') RETURNING id",
        ).bind(company_id).fetch_one(&pool).await.unwrap();
    link_bead_to_task(
        &pool,
        company_id,
        "hsm-claim-stale",
        stale_task,
        "test",
        "owner",
    )
    .await
    .unwrap();
    let stale_receipt: Uuid = sqlx::query_scalar(
            "INSERT INTO governance_events(company_id,actor,action,subject_type,subject_id,payload,severity,origin) VALUES($1,'test','authored_flywheel_bead_evidence_recorded','bead','hsm-claim-stale','{}','info','system') RETURNING id",
        ).bind(company_id).fetch_one(&pool).await.unwrap();
    sqlx::query(
            r#"INSERT INTO company_flywheel_bead_evidence(company_id,bead_id,task_id,snapshot_digest,captured_at,expires_at,gate_summary,capacity_summary,source_revision,recorded_by,receipt_id)
               VALUES($1,'hsm-claim-stale',$2,$3,now()-interval '2 hours',now()-interval '1 hour','{"all_required_passed":true,"critical":0}','{}','stale:test','test',$4)"#,
        ).bind(company_id).bind(stale_task).bind("a".repeat(64)).bind(stale_receipt)
        .execute(&pool).await.unwrap();
    let stale_state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-flywheel-claim-handoff"),
        Some(pool.clone()),
    );
    let (stale_selection_status, stale_selection) = selection_request(
            stale_state.clone(), company_id,
            json!({"task_id":stale_task,"agent_ref":"worker-a","idempotency_key":"selection-stale-evidence"}),
        ).await;
    assert_eq!(stale_selection_status, StatusCode::OK, "{stale_selection}");
    assert_eq!(
        stale_selection["recommendation"]["bead_evidence"]["status"],
        "stale"
    );
    let stale_decision: Uuid =
        serde_json::from_value(stale_selection["decision_id"].clone()).unwrap();
    let (stale_claim, stale_body) = claim_request(
        stale_state,
        company_id,
        stale_decision,
        "stale-claim",
        Some(token),
    )
    .await;
    assert_eq!(stale_claim, StatusCode::CONFLICT);
    assert_eq!(stale_body["reason"], "beads_evidence_not_current");
    let refusal_receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='authored_flywheel_claim_refused'",
        ).bind(company_id).fetch_one(&pool).await.unwrap();
    assert_eq!(refusal_receipts, 2);
}

#[sqlx::test(migrations = "./migrations")]
async fn direct_claim_offer_is_selector_free_and_only_prepares_outbox(pool: PgPool) {
    use crate::company_os::bead_correlation::link_bead_to_task;
    use crate::company_os::work_package_governance::hash_principal_token;

    let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('direct-claim-offer','Direct Claim Offer') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO company_autonomy_policies(company_id,max_concurrent_runs,daily_budget_usd) VALUES($1,2,10)")
            .bind(company_id).execute(&pool).await.unwrap();
    let agent_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,status,capabilities,budget_monthly_cents) VALUES($1,'worker-direct','active','rust',1000) RETURNING id",
        ).bind(company_id).fetch_one(&pool).await.unwrap();
    let token = "hsmp_direct_claim_worker";
    sqlx::query("INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,'worker-direct',$2,'test','company_agent',$3)")
            .bind(company_id).bind(hash_principal_token(token)).bind(agent_id).execute(&pool).await.unwrap();
    let binding_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_bindings(company_id,label,runtime_kind) VALUES($1,'worker-direct','test') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    let binding_token = "hsmp_direct_claim_binding_collision";
    sqlx::query("INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,'worker-direct',$2,'test','agent_binding',$3)")
            .bind(company_id).bind(hash_principal_token(binding_token)).bind(binding_id).execute(&pool).await.unwrap();
    let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number,owner_persona,capability_refs,priority,due_at) VALUES($1,'Direct','open',1,'worker-direct','[{\"kind\":\"skill\",\"ref\":\"rust\"}]',-999,now()+interval '10 years') RETURNING id",
        ).bind(company_id).fetch_one(&pool).await.unwrap();
    link_bead_to_task(
        &pool,
        company_id,
        "hsm-direct-claim",
        task_id,
        "test",
        "owner",
    )
    .await
    .unwrap();
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-direct-claim-offer"),
        Some(pool.clone()),
    );
    let now = Utc::now();
    let (evidence_status, evidence) = bead_evidence_request(
        state.clone(),
        company_id,
        json!({
            "bead_id":"hsm-direct-claim","task_id":task_id,
            "captured_at":now,"expires_at":now + chrono::Duration::hours(1),
            "gate_summary":{"all_required_passed":true,"critical":0},
            "capacity_summary":{"agents":1},"source_revision":"direct:red"
        }),
        true,
    )
    .await;
    assert_eq!(evidence_status, StatusCode::CREATED, "{evidence}");

    let (binding_status, binding_refusal) = direct_claim_request(
            state.clone(),
            company_id,
            json!({"task_id":task_id,"bead_id":"hsm-direct-claim","idempotency_key":"binding-collision"}),
            Some(binding_token),
        )
        .await;
    assert_eq!(
        binding_status,
        StatusCode::UNAUTHORIZED,
        "{binding_refusal}"
    );
    assert_eq!(
        binding_refusal["error"],
        "active company-agent principal identity required"
    );

    sqlx::query(
        r#"INSERT INTO tasks(company_id,title,state,display_number,priority,due_at)
               SELECT $1,'Higher ranked '||n,'open',n,100,now()
               FROM generate_series(2,56) n"#,
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .unwrap();
    let top = rank_ready_tasks(&pool, company_id, Some("worker-direct"), 50)
        .await
        .unwrap();
    assert_eq!(top.len(), 50);
    assert!(top
        .iter()
        .all(|recommendation| recommendation.task_id != task_id));

    let request = json!({"task_id":task_id,"bead_id":" hsm-direct-claim ","idempotency_key":"direct-claim-1"});
    let (first, second) = tokio::join!(
        direct_claim_request(state.clone(), company_id, request.clone(), Some(token)),
        direct_claim_request(state.clone(), company_id, request, Some(token)),
    );
    let ((status, response), (replay_status, replay)) = if first.0 == StatusCode::CREATED {
        (first, second)
    } else {
        (second, first)
    };
    assert_eq!(status, StatusCode::CREATED, "{response}");
    assert_eq!(replay_status, StatusCode::OK, "{replay}");
    assert_eq!(response["operation"]["id"], replay["operation"]["id"]);
    assert_eq!(replay["created"], false);
    assert_eq!(response["task_mutated"], false);
    assert!(response["next"]
        .as_str()
        .unwrap()
        .contains("trusted executor"));
    let task_state: String = sqlx::query_scalar("SELECT state FROM tasks WHERE id=$1")
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(task_state, "open");
    let counts: (i64, i64, i64, i64, i64) = sqlx::query_as(
            r#"SELECT
                (SELECT count(*) FROM company_bead_outbox_operations WHERE company_id=$1),
                (SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='authored_bead_outbox_prepared'),
                (SELECT count(*) FROM company_bead_outbox_events e JOIN company_bead_outbox_operations o ON o.id=e.operation_id WHERE o.company_id=$1 AND e.kind='prepared'),
                (SELECT count(*) FROM company_flywheel_selection_decisions WHERE company_id=$1),
                (SELECT count(*) FROM company_flywheel_claim_handoffs WHERE company_id=$1)"#,
        ).bind(company_id).fetch_one(&pool).await.unwrap();
    assert_eq!(counts, (1, 1, 1, 0, 0));

    sqlx::query("UPDATE company_agents SET name='worker-direct-renamed' WHERE id=$1")
        .bind(agent_id)
        .execute(&pool)
        .await
        .unwrap();
    let (renamed_status, renamed_replay) = direct_claim_request(
        state.clone(),
        company_id,
        json!({"task_id":task_id,"bead_id":"hsm-direct-claim","idempotency_key":"direct-claim-1"}),
        Some(token),
    )
    .await;
    assert_eq!(renamed_status, StatusCode::OK, "{renamed_replay}");
    assert_eq!(
        renamed_replay["operation"]["id"],
        response["operation"]["id"]
    );
    assert_eq!(renamed_replay["operation"]["created_by"], "worker-direct");
    sqlx::query("UPDATE company_agents SET name='worker-direct' WHERE id=$1")
        .bind(agent_id)
        .execute(&pool)
        .await
        .unwrap();

    let decision_receipt: Uuid = sqlx::query_scalar(
            r#"INSERT INTO governance_events(company_id,actor,action,subject_type,subject_id,payload,severity,origin)
               VALUES($1,'worker-direct','authored_flywheel_selection_recorded','task',$2,'{}','info','system') RETURNING id"#,
        )
        .bind(company_id)
        .bind(task_id.to_string())
        .fetch_one(&pool)
        .await
        .unwrap();
    let decision_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_flywheel_selection_decisions(
                   company_id,task_id,agent_ref,company_agent_id,idempotency_key,selector_version,score,
                   score_components,required_skills,matched_skills,capability_fit,
                   recommendation,created_by,receipt_id)
               VALUES($1,$2,'worker-direct',$3,'retrofit-selection','test.selector',999999,
                      '[]','[]','[]','exact',
                      '{"bead_evidence":{"bead_id":"hsm-direct-claim"}}',
                      'worker-direct',$4) RETURNING id"#,
    )
    .bind(company_id)
    .bind(task_id)
    .bind(agent_id)
    .bind(decision_receipt)
    .fetch_one(&pool)
    .await
    .unwrap();

    link_bead_to_task(
        &pool,
        company_id,
        "hsm-direct-claim-later-link",
        task_id,
        "test",
        "owner",
    )
    .await
    .unwrap();
    let (mismatch_status, mismatch) = direct_claim_request(
        state.clone(),
        company_id,
        json!({
            "task_id":task_id,
            "bead_id":"hsm-direct-claim-later-link",
            "idempotency_key":"direct-claim-provenance-mismatch",
            "selection_decision_id":decision_id,
        }),
        Some(token),
    )
    .await;
    assert_eq!(mismatch_status, StatusCode::CONFLICT, "{mismatch}");
    assert_eq!(
        mismatch["error"],
        "claim Bead does not match selection decision provenance"
    );
    let unchanged_counts: (i64, i64) = sqlx::query_as(
        r#"SELECT
                 (SELECT count(*) FROM company_bead_outbox_operations WHERE company_id=$1),
                 (SELECT count(*) FROM company_flywheel_claim_handoffs WHERE company_id=$1)"#,
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(unchanged_counts, (1, 0));

    let case_agent_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_agents(company_id,name,status,budget_monthly_cents)
           VALUES($1,'WORKER-DIRECT','active',1000) RETURNING id"#,
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let case_receipt: Uuid = sqlx::query_scalar(
            r#"INSERT INTO governance_events(company_id,actor,action,subject_type,subject_id,payload,severity,origin)
               VALUES($1,'WORKER-DIRECT','authored_flywheel_selection_recorded','task',$2,'{}','info','system') RETURNING id"#,
        )
        .bind(company_id)
        .bind(task_id.to_string())
        .fetch_one(&pool)
        .await
        .unwrap();
    let case_decision: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_flywheel_selection_decisions(
                   company_id,task_id,agent_ref,company_agent_id,idempotency_key,selector_version,score,
                   score_components,required_skills,matched_skills,capability_fit,
                   recommendation,created_by,receipt_id)
               VALUES($1,$2,'WORKER-DIRECT',$3,'case-collision-selection','test.selector',1,
                      '[]','[]','[]','exact',
                      '{"bead_evidence":{"bead_id":"hsm-direct-claim"}}',
                      'WORKER-DIRECT',$4) RETURNING id"#,
    )
    .bind(company_id)
    .bind(task_id)
    .bind(case_agent_id)
    .bind(case_receipt)
    .fetch_one(&pool)
    .await
    .unwrap();
    let (case_status, case_refusal) = direct_claim_request(
        state.clone(),
        company_id,
        json!({
            "task_id":task_id,
            "bead_id":"hsm-direct-claim",
            "idempotency_key":"case-collision-claim",
            "selection_decision_id":case_decision,
        }),
        Some(token),
    )
    .await;
    assert_eq!(case_status, StatusCode::FORBIDDEN, "{case_refusal}");
    assert_eq!(
        case_refusal["error"],
        "selection decision belongs to another principal"
    );

    let (retrofit_status, retrofit) = direct_claim_request(
        state.clone(),
        company_id,
        json!({
            "task_id":task_id,
            "bead_id":"hsm-direct-claim",
            "idempotency_key":"direct-claim-1",
            "selection_decision_id":decision_id,
        }),
        Some(token),
    )
    .await;
    assert_eq!(retrofit_status, StatusCode::CONFLICT, "{retrofit}");
    assert_eq!(
        retrofit["error"],
        "existing direct claim operation cannot acquire selection provenance"
    );
    let handoffs: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_flywheel_claim_handoffs WHERE company_id=$1",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(handoffs, 0);

    let (_, legacy_created) = crate::company_os::bead_outbox::prepare(
        &pool,
        crate::company_os::bead_outbox::PrepareRequest {
            company_id,
            bead_id: "hsm-direct-claim-later-link",
            task_id,
            run_id: None,
            operation: crate::company_os::bead_outbox::Operation::Claim,
            idempotency_key: "legacy-ungoverned-claim",
            actor: "worker-direct",
        },
    )
    .await
    .unwrap();
    assert!(legacy_created);
    let (legacy_replay_status, legacy_replay) = direct_claim_request(
        state,
        company_id,
        json!({
            "task_id":task_id,
            "bead_id":"hsm-direct-claim-later-link",
            "idempotency_key":"legacy-ungoverned-claim",
        }),
        Some(token),
    )
    .await;
    assert_eq!(
        legacy_replay_status,
        StatusCode::CONFLICT,
        "{legacy_replay}"
    );
    assert_eq!(
        legacy_replay["error"],
        "idempotency key is not bound to this governed claim request"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn direct_claim_offer_enforces_hold_capability_and_current_evidence(pool: PgPool) {
    use crate::company_os::bead_correlation::link_bead_to_task;
    use crate::company_os::work_package_governance::hash_principal_token;

    let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('direct-claim-refusals','Direct Claim Refusals') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO company_autonomy_policies(company_id,max_concurrent_runs,daily_budget_usd) VALUES($1,2,100)")
            .bind(company_id).execute(&pool).await.unwrap();
    let agent_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,status,capabilities,budget_monthly_cents) VALUES($1,'worker-refusal','active','rust',1000) RETURNING id",
        ).bind(company_id).fetch_one(&pool).await.unwrap();
    let token = "hsmp_direct_claim_refusal";
    sqlx::query("INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,'worker-refusal',$2,'test','company_agent',$3)")
            .bind(company_id).bind(hash_principal_token(token)).bind(agent_id).execute(&pool).await.unwrap();

    let hold_task: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number,owner_persona,capability_refs) VALUES($1,'Held','open',1,'worker-refusal','[{\"kind\":\"skill\",\"ref\":\"rust\"}]') RETURNING id",
        ).bind(company_id).fetch_one(&pool).await.unwrap();
    let capability_task: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number,owner_persona,capability_refs) VALUES($1,'Capability','open',2,'worker-refusal','[{\"kind\":\"skill\",\"ref\":\"python\"}]') RETURNING id",
        ).bind(company_id).fetch_one(&pool).await.unwrap();
    let evidence_task: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number,owner_persona,capability_refs) VALUES($1,'Evidence','open',3,'worker-refusal','[{\"kind\":\"skill\",\"ref\":\"rust\"}]') RETURNING id",
        ).bind(company_id).fetch_one(&pool).await.unwrap();
    let budget_task: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number,owner_persona,capability_refs) VALUES($1,'Budget','open',4,'worker-refusal','[{\"kind\":\"skill\",\"ref\":\"rust\"}]') RETURNING id",
        ).bind(company_id).fetch_one(&pool).await.unwrap();
    for (bead_id, task_id) in [
        ("hsm-direct-held", hold_task),
        ("hsm-direct-capability", capability_task),
        ("hsm-direct-evidence", evidence_task),
        ("hsm-direct-budget", budget_task),
    ] {
        link_bead_to_task(&pool, company_id, bead_id, task_id, "test", "owner")
            .await
            .unwrap();
    }
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-direct-claim-refusals"),
        Some(pool.clone()),
    );
    let now = Utc::now();
    for (bead_id, task_id, gates) in [
        (
            "hsm-direct-held",
            hold_task,
            json!({"all_required_passed":true,"critical":0}),
        ),
        (
            "hsm-direct-capability",
            capability_task,
            json!({"all_required_passed":true,"critical":0}),
        ),
        (
            "hsm-direct-evidence",
            evidence_task,
            json!({"all_required_passed":false,"critical":1}),
        ),
        (
            "hsm-direct-budget",
            budget_task,
            json!({"all_required_passed":true,"critical":0}),
        ),
    ] {
        let (status, evidence) = bead_evidence_request(
            state.clone(),
            company_id,
            json!({
                "bead_id":bead_id,"task_id":task_id,
                "captured_at":now,"expires_at":now + chrono::Duration::hours(1),
                "gate_summary":gates,"capacity_summary":{"agents":1},
                "source_revision":format!("refusal:{bead_id}"),
            }),
            true,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{evidence}");
    }
    let hold_receipt: Uuid = sqlx::query_scalar(
            r#"INSERT INTO governance_events(company_id,actor,action,subject_type,subject_id,payload,severity,origin)
               VALUES($1,'operator','authored_admission_override_applied','task',$2,'{}','info','system') RETURNING id"#,
        )
        .bind(company_id)
        .bind(hold_task.to_string())
        .fetch_one(&pool)
        .await
        .unwrap();
    sqlx::query(
            r#"INSERT INTO company_flywheel_admission_overrides(company_id,task_id,action,reason,actor,receipt_id)
               VALUES($1,$2,'hold','test hold','operator',$3)"#,
        )
        .bind(company_id)
        .bind(hold_task)
        .bind(hold_receipt)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
            "INSERT INTO spend_events(company_id,agent_ref,kind,amount) VALUES($1,'WORKER-REFUSAL','llm',10.00)",
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .unwrap();

    for (task_id, bead_id, key, reason) in [
        (hold_task, "hsm-direct-held", "held", "operator_held"),
        (
            capability_task,
            "hsm-direct-capability",
            "capability",
            "required_skill_unavailable",
        ),
        (
            evidence_task,
            "hsm-direct-evidence",
            "evidence",
            "beads_evidence_not_current",
        ),
        (
            budget_task,
            "hsm-direct-budget",
            "budget",
            "agent_monthly_budget_exhausted",
        ),
    ] {
        let (status, refusal) = direct_claim_request(
            state.clone(),
            company_id,
            json!({"task_id":task_id,"bead_id":bead_id,"idempotency_key":key}),
            Some(token),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{refusal}");
        assert_eq!(refusal["reason"], reason);
    }
    sqlx::query("UPDATE company_agents SET name='worker-refusal-renamed' WHERE id=$1")
        .bind(agent_id)
        .execute(&pool)
        .await
        .unwrap();
    let (replay_status, replay) = direct_claim_request(
        state.clone(),
        company_id,
        json!({"task_id":hold_task,"bead_id":"hsm-direct-held","idempotency_key":"held"}),
        Some(token),
    )
    .await;
    assert_eq!(replay_status, StatusCode::CONFLICT, "{replay}");
    assert_eq!(replay["reason"], "operator_held");
    sqlx::query("UPDATE company_agents SET name='worker-refusal' WHERE id=$1")
        .bind(agent_id)
        .execute(&pool)
        .await
        .unwrap();
    let (rebound_status, rebound) = direct_claim_request(
            state,
            company_id,
            json!({"task_id":capability_task,"bead_id":"hsm-direct-capability","idempotency_key":"held"}),
            Some(token),
        )
        .await;
    assert_eq!(rebound_status, StatusCode::CONFLICT, "{rebound}");
    assert_eq!(
        rebound["error"],
        "idempotency key is bound to a different governed claim request"
    );
    let receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='authored_flywheel_claim_refused'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(receipts, 4);
}

#[sqlx::test(migrations = "./migrations")]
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
    let now = Utc::now();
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
                "captured_at":now,"expires_at":now + chrono::Duration::hours(1),
                "gate_summary":{"all_required_passed":true,"critical":0},
                "capacity_summary":{"agents":1},"source_revision":format!("capacity:{bead_id}")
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
