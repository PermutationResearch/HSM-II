use super::*;
use axum::{
    body::{to_bytes, Body},
    http::{HeaderValue, Method, Request},
};
use sha2::{Digest, Sha256};
use tower::ServiceExt;

async fn request(
    state: ConsoleState,
    method: Method,
    uri: String,
    body: Value,
) -> (StatusCode, Value) {
    let response = router()
        .with_state(state)
        .oneshot(
            Request::builder()
                .method(method)
                .uri(uri)
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}

async fn control_request(
    state: ConsoleState,
    company_id: Uuid,
    body: Value,
) -> (StatusCode, Value) {
    let response = router()
        .with_state(state)
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!(
                    "/api/company/companies/{company_id}/flywheel/exploration-canary"
                ))
                .header("content-type", "application/json")
                .header(
                    crate::company_os::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                    company_token(company_id),
                )
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}

fn company_token(company_id: Uuid) -> String {
    format!("hsmp_canary_{company_id}")
}

async fn control_request_with_token(
    state: ConsoleState,
    company_id: Uuid,
    actor: &str,
    token: Option<&str>,
    action: &str,
    reason: &str,
    readiness: Option<(Uuid, Uuid)>,
) -> (StatusCode, Value) {
    let mut request = Request::builder()
        .method(Method::POST)
        .uri(format!(
            "/api/company/companies/{company_id}/flywheel/exploration-canary"
        ))
        .header("content-type", "application/json")
        .body(Body::from(
            json!({
                "action":action,
                "actor":actor,
                "reason":reason,
                "max_score_gap":5,
                "blast_radius_bps":500,
                "approval_expires_at":Utc::now()+chrono::Duration::hours(1),
                "review_artifact_id":readiness.map(|(artifact_id, _)| artifact_id),
                "calibration_candidate_id":readiness.map(|(_, candidate_id)| candidate_id),
            })
            .to_string(),
        ))
        .unwrap();
    if let Some(token) = token {
        request.headers_mut().insert(
            crate::company_os::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            HeaderValue::from_str(token).unwrap(),
        );
    }
    let response = router().with_state(state).oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}

async fn selection_request(
    state: ConsoleState,
    company_id: Uuid,
    task_id: Uuid,
    key: &str,
) -> (StatusCode, Value) {
    let response = router()
        .with_state(state)
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!(
                    "/api/company/companies/{company_id}/flywheel/selection-decisions"
                ))
                .header("content-type", "application/json")
                .header(
                    crate::company_os::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                    company_token(company_id),
                )
                .body(Body::from(
                    json!({"task_id":task_id,"idempotency_key":key,"actor":"owner"}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}

async fn seed_company(pool: &PgPool, slug: &str) -> (Uuid, ConsoleState) {
    let company_id: Uuid =
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$2) RETURNING id")
            .bind(slug)
            .bind(slug)
            .fetch_one(pool)
            .await
            .unwrap();
    let owner_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_agents(
               company_id,name,role,status,budget_monthly_cents,capabilities,adapter_config
           ) VALUES($1,'owner','owner','active',100000,'','{}') RETURNING id"#,
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .unwrap();
    let owner_token_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_principal_tokens(
               company_id,principal,token_hash,created_by,principal_kind,principal_id
           ) VALUES($1,'owner',$2,'test','company_agent',$3) RETURNING id"#,
    )
    .bind(company_id)
    .bind(
        crate::company_os::work_package_governance::hash_principal_token(&company_token(
            company_id,
        )),
    )
    .bind(owner_id)
    .fetch_one(pool)
    .await
    .unwrap();
    // The sealed canary authority table is intentionally not runtime-writable.
    // SQLx companies are created after migrations, so fixture setup enrolls
    // the original owner while still connected as migration authority.
    sqlx::query(
        r#"INSERT INTO company_flywheel_canary_admin_authorities(
               company_id,principal_token_id,principal_id,principal_name,
               principal_role,token_hash,token_expires_at
           )
           SELECT token.company_id,token.id,token.principal_id,agent.name,
                  lower(agent.role),token.token_hash,token.expires_at
             FROM company_principal_tokens token
             JOIN company_agents agent
               ON agent.company_id=token.company_id AND agent.id=token.principal_id
            WHERE token.company_id=$1 AND token.id=$2"#,
    )
    .bind(company_id)
    .bind(owner_token_id)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO company_autonomy_policies(company_id,max_concurrent_runs,daily_budget_usd) VALUES($1,10,1000)",
    )
    .bind(company_id)
    .execute(pool)
    .await
    .unwrap();
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-flywheel-canary-test"),
        Some(pool.clone()),
    );
    (company_id, state)
}

async fn seed_canary_readiness(pool: &PgPool, company_id: Uuid) -> (Uuid, Uuid) {
    let task_id: Uuid = match sqlx::query_scalar(
        "SELECT id FROM tasks WHERE company_id=$1 ORDER BY created_at,id LIMIT 1",
    )
    .bind(company_id)
    .fetch_optional(pool)
    .await
    .unwrap()
    {
        Some(task_id) => task_id,
        None => sqlx::query_scalar(
            r#"INSERT INTO tasks(
                   company_id,title,state,display_number,owner_persona,priority,capability_refs
               ) VALUES(
                   $1,'independent canary review','open',
                   (SELECT COALESCE(max(display_number),0)+1 FROM tasks WHERE company_id=$1),
                   'owner',0,'[]'
               ) RETURNING id"#,
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap(),
    };
    let run_id: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_runs(id,company_id,task_id,status) VALUES(gen_random_uuid(),$1,$2,'success') RETURNING id",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(pool)
    .await
    .unwrap();
    let repository_id = Uuid::new_v4();
    let publication_request_id = Uuid::new_v4();
    let workspace_slug = format!("flywheel-canary-review-{company_id}");
    let commit_id = "c".repeat(40);
    let content_digest = "d".repeat(64);
    let patch = "canary readiness review artifact";
    let patch_digest = format!("{:x}", Sha256::digest(patch.as_bytes()));
    let changed_file_proof = json!({
        "snapshot": {"backend":"git"},
        "paths": ["src/canary.rs"],
        "ignored_paths": []
    });
    let artifact_id: Uuid = {
        let mut ledger = pool.begin().await.unwrap();
        sqlx::query("SET LOCAL ROLE hsm_vcs_ledger_owner")
            .execute(&mut *ledger)
            .await
            .unwrap();
        sqlx::query(
            r#"INSERT INTO company_vcs_repositories(
                   company_id,repository_id,canonical_root,backend,root_device,root_inode,generation
               ) VALUES($1,$2,$3,'git',1,1,1)"#,
        )
        .bind(company_id)
        .bind(repository_id)
        .bind(format!("/tmp/flywheel-canary-review-{repository_id}"))
        .execute(&mut *ledger)
        .await
        .unwrap();
        sqlx::query(
            r#"INSERT INTO company_vcs_broker_publications(
                   company_id,request_id,repository_id,repository_generation,task_id,run_id,
                   agent_id,workspace_generation,workspace_slug,backend,state,content_digest,
                   vcs_commit_id,successor_device,successor_inode,completed_at
               ) VALUES($1,$2,$3,1,$4,$5,'independent-reviewer',1,$6,'git','completed',
                        $7,$8,1,2,clock_timestamp())"#,
        )
        .bind(company_id)
        .bind(publication_request_id)
        .bind(repository_id)
        .bind(task_id)
        .bind(run_id)
        .bind(&workspace_slug)
        .bind(&content_digest)
        .bind(&commit_id)
        .execute(&mut *ledger)
        .await
        .unwrap();
        let artifact_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_vcs_review_artifacts(
                   company_id,publication_request_id,patch,patch_digest,changed_file_proof,
                   changed_file_proof_key,files,workspace_capability_fingerprint
               ) VALUES($1,$2,$3,$4,$5,$6,$7,$8) RETURNING id"#,
        )
        .bind(company_id)
        .bind(publication_request_id)
        .bind(patch)
        .bind(&patch_digest)
        .bind(SqlxJson(changed_file_proof))
        .bind("e".repeat(64))
        .bind(SqlxJson(json!([{"path":"src/canary.rs"}])))
        .bind("f".repeat(64))
        .fetch_one(&mut *ledger)
        .await
        .unwrap();
        ledger.commit().await.unwrap();
        artifact_id
    };
    let candidate_id: Uuid = {
        let mut review = pool.begin().await.unwrap();
        sqlx::query("SET LOCAL ROLE hsm_review_ledger_owner")
            .execute(&mut *review)
            .await
            .unwrap();
        let candidate_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_review_policy_candidates(
                   company_id,review_artifact_id,task_id,run_id,patch_digest,candidate_digest,
                   pattern_fingerprint,delta,support_outcome_ids,counterexample_outcome_ids,
                   held_out_eval,eval_pack_digest,eligible,refusal_reasons,created_by
               ) VALUES($1,$2,$3,$4,$5,$6,$7,$8,'{}','{}',$9,$10,true,'{}',
                        'independent-reviewer') RETURNING id"#,
        )
        .bind(company_id)
        .bind(artifact_id)
        .bind(task_id)
        .bind(run_id)
        .bind(&patch_digest)
        .bind("a".repeat(64))
        .bind("b".repeat(64))
        .bind(SqlxJson(json!({
            "pattern_fingerprint":"b".repeat(64),
            "action":"suppress_exact_pattern",
            "rationale":"independent canary readiness fixture"
        })))
        .bind(SqlxJson(json!({
            "pack_digest":"c".repeat(64),
            "artifact_count":8,
            "semantic_anchors":50,
            "retained_semantic_anchors":50,
            "forbidden_omissions":0,
            "baseline_false_positives":7,
            "candidate_false_positives":3,
            "baseline_accepted_yield":12,
            "candidate_accepted_yield":12
        })))
        .bind("c".repeat(64))
        .fetch_one(&mut *review)
        .await
        .unwrap();
        review.commit().await.unwrap();
        candidate_id
    };
    (artifact_id, candidate_id)
}

async fn seed_pair(pool: &PgPool, company_id: Uuid) -> (Uuid, Uuid) {
    let first: Uuid = sqlx::query_scalar(
        r#"INSERT INTO tasks(
               company_id,title,state,display_number,owner_persona,priority,capability_refs
           ) VALUES($1,'near tie A','open',1,'owner',0,'[]') RETURNING id"#,
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .unwrap();
    let second: Uuid = sqlx::query_scalar(
        r#"INSERT INTO tasks(
               company_id,title,state,display_number,owner_persona,priority,capability_refs
           ) VALUES($1,'near tie B','open',2,'owner',0,'[]') RETURNING id"#,
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .unwrap();
    (first, second)
}

async fn seed_current_bead_evidence(
    pool: &PgPool,
    state: ConsoleState,
    company_id: Uuid,
    task_id: Uuid,
    bead_id: &str,
) {
    sqlx::query(
        r#"INSERT INTO bead_task_correlations(
               company_id,bead_id,task_id,phase,provenance,created_by
           ) VALUES($1,$2,$3,'linked','canary-execution-recheck','test')"#,
    )
    .bind(company_id)
    .bind(bead_id)
    .bind(task_id)
    .execute(pool)
    .await
    .unwrap();
    let now: DateTime<Utc> = sqlx::query_scalar("SELECT clock_timestamp()")
        .fetch_one(pool)
        .await
        .unwrap();
    let (status, evidence) = super::tests::bead_evidence_request(
        state,
        company_id,
        json!({
            "bead_id":bead_id,
            "task_id":task_id,
            "canonical_status":"in_progress",
            "captured_at":now,
            "expires_at":now+chrono::Duration::hours(1),
            "gate_summary":{"all_required_passed":true,"critical":0},
            "capacity_summary":{"agents":10},
            "source_revision":super::tests::test_beads_source_revision("canary-execution-recheck"),
        }),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{evidence}");
}

async fn seed_denominator(pool: &PgPool, company_id: Uuid, task_id: Uuid, count: usize) {
    let author = super::tests::seed_selection_test_author(pool, company_id).await;
    for index in 0..count {
        let receipt_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO governance_events(
                   company_id,actor,action,subject_type,subject_id,payload,severity,origin
               ) VALUES($1,'owner','authored_flywheel_selection_recorded','task',$2,'{}','info','system')
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(task_id.to_string())
        .fetch_one(pool)
        .await
        .unwrap();
        sqlx::query(
            r#"INSERT INTO company_flywheel_selection_decisions(
                   company_id,task_id,idempotency_key,selector_version,score,
                   score_components,required_skills,matched_skills,capability_fit,
                   recommendation,created_by,receipt_id,author_principal_kind,
                   author_principal_id,author_principal_token_id
               ) VALUES($1,$2,$3,$4,0,'[]','[]','[]','not_required',$5,
                        'selection-test-author',$6,'company_agent',$7,$8)"#,
        )
        .bind(company_id)
        .bind(task_id)
        .bind(format!("canary-denominator-{index}-{receipt_id}"))
        .bind(SELECTOR_VERSION)
        .bind(SqlxJson(json!({
            "task_id":task_id,
            "advisory_context_digest":"0".repeat(64),
            "advisory_only":true,
        })))
        .bind(receipt_id)
        .bind(author.principal_id)
        .bind(author.principal_token_id)
        .execute(pool)
        .await
        .unwrap();
    }
}

async fn mint_agent_token(pool: &PgPool, company_id: Uuid, principal: &str, role: &str) -> String {
    let principal_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_agents(company_id,name,role,status,adapter_config)
           VALUES($1,$2,$3,'active','{}')
           ON CONFLICT(company_id,name) DO UPDATE SET role=excluded.role,status='active'
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(principal)
    .bind(role)
    .fetch_one(pool)
    .await
    .unwrap();
    let token = crate::company_os::work_package_governance::mint_principal_token();
    sqlx::query(
        r#"INSERT INTO company_principal_tokens(
               company_id,principal,token_hash,created_by,principal_kind,principal_id
           ) VALUES($1,$2,$3,'test','company_agent',$4)"#,
    )
    .bind(company_id)
    .bind(principal)
    .bind(crate::company_os::work_package_governance::hash_principal_token(&token))
    .bind(principal_id)
    .execute(pool)
    .await
    .unwrap();
    token
}

#[derive(Clone, Copy, Debug)]
enum UnsafeCanaryCase {
    Urgent,
    HighPriority,
    HumanGated,
    Held,
    CapabilityBearing,
    CapacityEdge,
    BudgetEdge,
    StaleEvidence,
    ActiveExternalOperation,
}

async fn assert_unsafe_case_falls_back(pool: &PgPool, case: UnsafeCanaryCase, index: usize) {
    let slug = format!("flywheel-canary-exclusion-{index}");
    let (company_id, state) = seed_company(pool, &slug).await;
    let (first, second) = seed_pair(pool, company_id).await;
    match case {
        UnsafeCanaryCase::Urgent => {
            sqlx::query(
                "UPDATE tasks SET due_at=clock_timestamp()+interval '1 hour' WHERE company_id=$1",
            )
            .bind(company_id)
            .execute(pool)
            .await
            .unwrap();
        }
        UnsafeCanaryCase::HighPriority => {
            sqlx::query("UPDATE tasks SET priority=1 WHERE company_id=$1")
                .bind(company_id)
                .execute(pool)
                .await
                .unwrap();
        }
        UnsafeCanaryCase::HumanGated => {
            // NOTE: this exercises the base ready-task filter (t.requires_human=false),
            // which drops `second` before it ever reaches pair_is_low_risk, not a
            // canary-specific exclusion. It proves the selector never hands a
            // human-gated task to the randomized canary path, but unlike the other
            // cases in this matrix it does not test pair_is_low_risk's own checks.
            sqlx::query("UPDATE tasks SET requires_human=true WHERE company_id=$1 AND id=$2")
                .bind(company_id)
                .bind(second)
                .execute(pool)
                .await
                .unwrap();
        }
        UnsafeCanaryCase::Held => {
            // NOTE: same caveat as HumanGated above — the base ready-task filter
            // (NOT EXISTS hold override) removes `second` before pair_is_low_risk
            // runs, so this also verifies upstream admission, not canary logic.
            let receipt_id: Uuid = sqlx::query_scalar(
                r#"INSERT INTO governance_events(
                       company_id,actor,action,subject_type,subject_id,payload,severity,origin
                   ) VALUES($1,'owner','authored_admission_override_applied','task',$2,
                            '{}','warning','system') RETURNING id"#,
            )
            .bind(company_id)
            .bind(second.to_string())
            .fetch_one(pool)
            .await
            .unwrap();
            sqlx::query(
                r#"INSERT INTO company_flywheel_admission_overrides(
                       company_id,task_id,action,reason,actor,receipt_id
                   ) VALUES($1,$2,'hold','canary exclusion test','owner',$3)"#,
            )
            .bind(company_id)
            .bind(second)
            .bind(receipt_id)
            .execute(pool)
            .await
            .unwrap();
        }
        UnsafeCanaryCase::CapabilityBearing => {
            sqlx::query("UPDATE company_agents SET capabilities='rust' WHERE company_id=$1 AND name='owner'")
                .bind(company_id)
                .execute(pool)
                .await
                .unwrap();
            sqlx::query(
                r#"UPDATE tasks SET capability_refs='[{"kind":"skill","ref":"rust"}]'
                    WHERE company_id=$1"#,
            )
            .bind(company_id)
            .execute(pool)
            .await
            .unwrap();
        }
        UnsafeCanaryCase::CapacityEdge => {
            sqlx::query(
                "UPDATE company_autonomy_policies SET max_concurrent_runs=1 WHERE company_id=$1",
            )
            .bind(company_id)
            .execute(pool)
            .await
            .unwrap();
        }
        UnsafeCanaryCase::BudgetEdge => {
            let owner_id: Uuid = sqlx::query_scalar(
                "SELECT id FROM company_agents WHERE company_id=$1 AND name='owner'",
            )
            .bind(company_id)
            .fetch_one(pool)
            .await
            .unwrap();
            sqlx::query(
                "UPDATE company_autonomy_policies SET daily_budget_usd=1 WHERE company_id=$1",
            )
            .bind(company_id)
            .execute(pool)
            .await
            .unwrap();
            sqlx::query(
                "UPDATE company_agents SET budget_monthly_cents=100 WHERE company_id=$1 AND id=$2",
            )
            .bind(company_id)
            .bind(owner_id)
            .execute(pool)
            .await
            .unwrap();
            sqlx::query(
                "INSERT INTO spend_events(company_id,company_agent_id,agent_ref,kind,amount) VALUES($1,$2,'owner','llm',0.81)",
            )
            .bind(company_id)
            .bind(owner_id)
            .execute(pool)
            .await
            .unwrap();
        }
        UnsafeCanaryCase::StaleEvidence => {
            for (task_id, bead_id) in [(first, "hsm-stale-first"), (second, "hsm-stale-second")] {
                sqlx::query(
                    r#"INSERT INTO bead_task_correlations(
                           company_id,bead_id,task_id,phase,provenance,created_by
                       ) VALUES($1,$2,$3,'linked','canary-test','test')"#,
                )
                .bind(company_id)
                .bind(bead_id)
                .bind(task_id)
                .execute(pool)
                .await
                .unwrap();
                let receipt_id: Uuid = sqlx::query_scalar(
                    r#"INSERT INTO governance_events(
                           company_id,actor,action,subject_type,subject_id,payload,severity,origin
                       ) VALUES($1,'test','authored_flywheel_bead_evidence_recorded','task',$2,
                                '{}','info','system') RETURNING id"#,
                )
                .bind(company_id)
                .bind(task_id.to_string())
                .fetch_one(pool)
                .await
                .unwrap();
                sqlx::query(
                    r#"INSERT INTO company_flywheel_bead_evidence(
                           company_id,bead_id,task_id,snapshot_digest,captured_at,expires_at,
                           gate_summary,capacity_summary,source_revision,recorded_by,receipt_id
                       ) VALUES($1,$2,$3,$4,clock_timestamp()-interval '2 hours',
                                clock_timestamp()-interval '1 hour','{}','{}','test','test',$5)"#,
                )
                .bind(company_id)
                .bind(bead_id)
                .bind(task_id)
                .bind(format!("{index:064x}"))
                .bind(receipt_id)
                .execute(pool)
                .await
                .unwrap();
            }
        }
        UnsafeCanaryCase::ActiveExternalOperation => {
            let receipt_id: Uuid = sqlx::query_scalar(
                r#"INSERT INTO governance_events(
                       company_id,actor,action,subject_type,subject_id,payload,severity,origin
                   ) VALUES($1,'test','authored_bead_operation_prepared','task',$2,
                            '{}','info','system') RETURNING id"#,
            )
            .bind(company_id)
            .bind(second.to_string())
            .fetch_one(pool)
            .await
            .unwrap();
            sqlx::query(
                r#"INSERT INTO company_bead_outbox_operations(
                       company_id,bead_id,task_id,operation,idempotency_key,request_hash,
                       status,receipt_id,created_by
                   ) VALUES($1,'hsm-canary-active',$2,'claim',$3,$4,'prepared',$5,'test')"#,
            )
            .bind(company_id)
            .bind(second)
            .bind(format!("canary-active-{index}"))
            .bind("a".repeat(64))
            .bind(receipt_id)
            .execute(pool)
            .await
            .unwrap();
        }
    }

    let ranked = rank_ready_tasks(pool, company_id, None, 20).await.unwrap();
    assert!(!ranked.is_empty(), "{case:?} removed the entire frontier");
    let requested = ranked[0].task_id;
    let (approval_status, approval) =
        approve(pool, state.clone(), company_id, "exclusion matrix").await;
    assert_eq!(approval_status, StatusCode::CREATED, "{case:?}: {approval}");
    seed_denominator(pool, company_id, requested, 19).await;
    let (status, decision) = selection_request(
        state,
        company_id,
        requested,
        &format!("canary-exclusion-{index}"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{case:?}: {decision}");
    assert!(
        decision["recommendation"].get("canary").is_none(),
        "{case:?} escaped into randomized selection: {decision}"
    );
    let mode: String = sqlx::query_scalar(
        r#"SELECT assignment_mode
             FROM company_flywheel_exploration_decisions
            WHERE company_id=$1 AND selection_decision_id=$2"#,
    )
    .bind(company_id)
    .bind(Uuid::parse_str(decision["decision_id"].as_str().unwrap()).unwrap())
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(mode, "deterministic_shadow", "{case:?}");
}

async fn persist_forged_canary_assignment(
    pool: &PgPool,
    company_id: Uuid,
    candidates: &[FlywheelRecommendation],
    selected_task_id: Uuid,
    slate_context_digest: String,
    assignment: exploration::EffectiveExplorationAssignment,
    label: &str,
) -> String {
    let context_digest = "c".repeat(64);
    let author = super::tests::seed_selection_test_author(pool, company_id).await;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .unwrap();
    let receipt_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO governance_events(
               company_id,actor,action,subject_type,subject_id,payload,severity,origin
           ) VALUES($1,'test','authored_flywheel_selection_recorded','task',$2,
                    '{}','info','system') RETURNING id"#,
    )
    .bind(company_id)
    .bind(selected_task_id.to_string())
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    let decision_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_flywheel_selection_decisions(
               company_id,task_id,idempotency_key,selector_version,score,score_components,
               required_skills,matched_skills,capability_fit,recommendation,created_by,receipt_id,
               author_principal_kind,author_principal_id,author_principal_token_id
           ) VALUES($1,$2,$3,$4,0,'[]','[]','[]','not_required',$5,
                    'selection-test-author',$6,'company_agent',$7,$8)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(selected_task_id)
    .bind(format!("forged-canary-{label}-{}", Uuid::new_v4()))
    .bind(SELECTOR_VERSION)
    .bind(SqlxJson(json!({
        "task_id":selected_task_id,
        "advisory_context_digest":context_digest,
        "advisory_only":true,
    })))
    .bind(receipt_id)
    .bind(author.principal_id)
    .bind(author.principal_token_id)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    let result = super::super::flywheel_dynamics::persist_selection_slate_tx(
        &mut tx,
        company_id,
        decision_id,
        selected_task_id,
        candidates,
        candidates.len() as i32,
        &context_digest,
        Some((assignment, slate_context_digest)),
    )
    .await;
    match result {
        Ok(_) => {
            tx.rollback().await.unwrap();
            panic!("forged {label} canary evidence was accepted")
        }
        Err(error) => {
            let message = error.to_string();
            tx.rollback().await.unwrap();
            message
        }
    }
}

async fn approve(
    pool: &PgPool,
    state: ConsoleState,
    company_id: Uuid,
    reason: &str,
) -> (StatusCode, Value) {
    let readiness = seed_canary_readiness(pool, company_id).await;
    control_request(
        state,
        company_id,
        json!({
            "action":"approve",
            "actor":"owner",
            "reason":reason,
            "max_score_gap":5,
            "blast_radius_bps":500,
            "approval_expires_at":Utc::now()+chrono::Duration::hours(1),
            "review_artifact_id":readiness.0,
            "calibration_candidate_id":readiness.1,
        }),
    )
    .await
}

async fn prepare_live_canary_for_kill(
    pool: &PgPool,
    state: ConsoleState,
    company_id: Uuid,
    label: &str,
) -> (Uuid, Uuid) {
    let (first, second) = seed_pair(pool, company_id).await;
    seed_current_bead_evidence(
        pool,
        state.clone(),
        company_id,
        first,
        &format!("hsm-kill-{label}-first"),
    )
    .await;
    seed_current_bead_evidence(
        pool,
        state.clone(),
        company_id,
        second,
        &format!("hsm-kill-{label}-second"),
    )
    .await;
    let ranked = rank_ready_tasks(pool, company_id, None, 20).await.unwrap();
    let requested = ranked[0].task_id;
    let (approval_status, approval) = approve(
        pool,
        state.clone(),
        company_id,
        &format!("approve {label} rollback proof"),
    )
    .await;
    assert_eq!(approval_status, StatusCode::CREATED, "{approval}");
    seed_denominator(pool, company_id, first, 19).await;
    let (selection_status, selection) = selection_request(
        state.clone(),
        company_id,
        requested,
        &format!("kill-{label}-canary"),
    )
    .await;
    assert_eq!(selection_status, StatusCode::OK, "{selection}");
    assert_eq!(
        selection["recommendation"]["canary"]["assignmentMode"], "randomized_canary",
        "{selection}"
    );
    let decision_id = Uuid::parse_str(selection["decision_id"].as_str().unwrap()).unwrap();
    let (claim_status, claim) = super::tests::claim_request(
        state,
        company_id,
        decision_id,
        &format!("kill-{label}-claim"),
        Some(&company_token(company_id)),
    )
    .await;
    assert_eq!(claim_status, StatusCode::CREATED, "{claim}");
    let operation_id = Uuid::parse_str(claim["operation"]["id"].as_str().unwrap()).unwrap();
    (requested, operation_id)
}

async fn assert_kill_reaches_selection_and_execution(
    pool: &PgPool,
    state: ConsoleState,
    company_id: Uuid,
    requested: Uuid,
    operation_id: Uuid,
    label: &str,
) {
    let ranked = rank_ready_tasks(pool, company_id, None, 20).await.unwrap();
    let mut plan_tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .unwrap();
    let plan = canary::plan_assignment_tx(&mut plan_tx, company_id, requested, &ranked)
        .await
        .unwrap();
    plan_tx.rollback().await.unwrap();
    assert!(plan.is_none(), "{label} kill still produced a canary plan");

    let (selection_status, selection) =
        selection_request(state, company_id, requested, &format!("kill-{label}-after")).await;
    assert_eq!(selection_status, StatusCode::OK, "{selection}");
    let mode: String = sqlx::query_scalar(
        r#"SELECT assignment_mode
             FROM company_flywheel_exploration_decisions
            WHERE company_id=$1 AND selection_decision_id=$2"#,
    )
    .bind(company_id)
    .bind(Uuid::parse_str(selection["decision_id"].as_str().unwrap()).unwrap())
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(mode, "deterministic_shadow");

    let begin_error = crate::company_os::bead_outbox::begin_execution(
        pool,
        company_id,
        operation_id,
        &format!("kill-{label}-execution"),
        "test-executor",
        "v1",
    )
    .await
    .unwrap_err();
    assert!(begin_error.contains("randomized canary claim execution was refused because an exploration kill control is active"), "{begin_error}");
    let retained: (i64, i64, i64) = sqlx::query_as(
        r#"SELECT
             (SELECT count(*) FROM company_bead_outbox_attempts WHERE operation_id=$1),
             (SELECT count(*) FROM company_flywheel_authority_breaches
               WHERE company_id=$2 AND operation_id=$1),
             (SELECT count(*) FROM company_flywheel_exploration_decisions
               WHERE company_id=$2 AND assignment_mode='randomized_canary')"#,
    )
    .bind(operation_id)
    .bind(company_id)
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(retained, (0, 0, 1), "{label} rollback evidence drifted");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn policy_company_and_global_kills_stop_live_selection_and_prepared_execution(pool: PgPool) {
    let (policy_company, policy_state) = seed_company(&pool, "flywheel-policy-kill-live").await;
    let (policy_requested, policy_operation) =
        prepare_live_canary_for_kill(&pool, policy_state.clone(), policy_company, "policy").await;
    let mut policy_tx = company_os_core::database::begin_tenant_transaction(&pool, policy_company)
        .await
        .unwrap();
    sqlx::query(
        r#"SELECT id FROM public.company_revoke_flywheel_exploration(
               $1,$2,'policy',$3,'live policy rollback proof'
           )"#,
    )
    .bind(policy_company)
    .bind(company_token(policy_company))
    .bind(exploration::CANARY_POLICY_VERSION)
    .execute(&mut *policy_tx)
    .await
    .unwrap();
    policy_tx.commit().await.unwrap();
    assert_kill_reaches_selection_and_execution(
        &pool,
        policy_state,
        policy_company,
        policy_requested,
        policy_operation,
        "policy",
    )
    .await;

    let (company_id, company_state) = seed_company(&pool, "flywheel-company-kill-live").await;
    let (company_requested, company_operation) =
        prepare_live_canary_for_kill(&pool, company_state.clone(), company_id, "company").await;
    let mut company_tx = company_os_core::database::begin_tenant_transaction(&pool, company_id)
        .await
        .unwrap();
    sqlx::query(
        r#"SELECT id FROM public.company_revoke_flywheel_exploration(
               $1,$2,'company',NULL,'live company rollback proof'
           )"#,
    )
    .bind(company_id)
    .bind(company_token(company_id))
    .execute(&mut *company_tx)
    .await
    .unwrap();
    company_tx.commit().await.unwrap();
    assert_kill_reaches_selection_and_execution(
        &pool,
        company_state,
        company_id,
        company_requested,
        company_operation,
        "company",
    )
    .await;

    let (global_first, global_first_state) =
        seed_company(&pool, "flywheel-global-kill-first-live").await;
    let (global_first_requested, global_first_operation) = prepare_live_canary_for_kill(
        &pool,
        global_first_state.clone(),
        global_first,
        "global-first",
    )
    .await;
    let (global_second, global_second_state) =
        seed_company(&pool, "flywheel-global-kill-second-live").await;
    let (global_second_requested, global_second_operation) = prepare_live_canary_for_kill(
        &pool,
        global_second_state.clone(),
        global_second,
        "global-second",
    )
    .await;
    let mut global_tx = pool.begin().await.unwrap();
    sqlx::query("SET LOCAL ROLE hsm_admin")
        .execute(&mut *global_tx)
        .await
        .unwrap();
    sqlx::query(
        "SELECT id FROM public.company_revoke_flywheel_exploration_global('live global rollback proof')",
    )
    .execute(&mut *global_tx)
    .await
    .unwrap();
    global_tx.commit().await.unwrap();
    assert_kill_reaches_selection_and_execution(
        &pool,
        global_first_state,
        global_first,
        global_first_requested,
        global_first_operation,
        "global-first",
    )
    .await;
    assert_kill_reaches_selection_and_execution(
        &pool,
        global_second_state,
        global_second,
        global_second_requested,
        global_second_operation,
        "global-second",
    )
    .await;
    let receipts: (i64, i64, i64) = sqlx::query_as(
        r#"SELECT
             (SELECT count(*) FROM company_flywheel_exploration_kill_receipts
               WHERE scope='policy' AND company_id=$1),
             (SELECT count(*) FROM company_flywheel_exploration_kill_receipts
               WHERE scope='company' AND company_id=$2),
             (SELECT count(*) FROM company_flywheel_global_exploration_kills)"#,
    )
    .bind(policy_company)
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(receipts, (1, 1, 1));
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn approved_canary_seals_exact_assignment_and_daily_blast_radius(pool: PgPool) {
    let (company_id, state) = seed_company(&pool, "flywheel-canary-live").await;
    let (first, second) = seed_pair(&pool, company_id).await;
    seed_current_bead_evidence(
        &pool,
        state.clone(),
        company_id,
        first,
        "hsm-canary-execution-first",
    )
    .await;
    seed_current_bead_evidence(
        &pool,
        state.clone(),
        company_id,
        second,
        "hsm-canary-execution-second",
    )
    .await;
    let ranked = rank_ready_tasks(&pool, company_id, None, 20).await.unwrap();
    assert_eq!(ranked.len(), 2);
    let requested = ranked[0].task_id;
    seed_denominator(&pool, company_id, first, 7).await;

    let (approval_status, approval) = approve(
        &pool,
        state.clone(),
        company_id,
        "operator approves one bounded low-risk canary",
    )
    .await;
    assert_eq!(approval_status, StatusCode::CREATED, "{approval}");
    assert_eq!(approval["effective"], true);
    seed_denominator(&pool, company_id, first, 19).await;

    let direct_ranked = rank_ready_tasks(&pool, company_id, None, 20).await.unwrap();
    let mut direct_tx = company_os_core::database::begin_tenant_transaction(&pool, company_id)
        .await
        .unwrap();
    let direct_plan =
        canary::plan_assignment_tx(&mut direct_tx, company_id, requested, &direct_ranked)
            .await
            .unwrap();
    direct_tx.rollback().await.unwrap();
    assert!(
        direct_plan.is_some(),
        "approved safe pair did not produce a canary plan: {direct_ranked:#?}"
    );

    let (status, decision) =
        selection_request(state.clone(), company_id, requested, "canary-live-1").await;
    assert_eq!(status, StatusCode::OK, "{decision}");
    assert_eq!(
        decision["recommendation"]["canary"]["requestedTaskId"],
        requested.to_string(),
        "{decision}"
    );
    assert_eq!(
        decision["recommendation"]["canary"]["assignmentMode"],
        "randomized_canary"
    );
    let decision_id = Uuid::parse_str(decision["decision_id"].as_str().unwrap()).unwrap();
    let evidence: (String, String, String, i16, Uuid) = sqlx::query_as(
        r#"SELECT assignment_mode,rng_algorithm,operator_response,chosen_rank,chosen_task_id
             FROM company_flywheel_exploration_decisions
            WHERE company_id=$1 AND selection_decision_id=$2"#,
    )
    .bind(company_id)
    .bind(decision_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(evidence.0, "randomized_canary");
    assert_eq!(evidence.1, "sha256-counter-v2");
    assert_eq!(evidence.2, "approved");
    assert!(matches!(evidence.3, 1 | 2));
    assert_eq!(
        evidence.4.to_string(),
        decision["recommendation"]["task_id"]
    );
    let propensities: Vec<(i16, String)> = sqlx::query_as(
        r#"SELECT rank,propensity::text
             FROM company_flywheel_exploration_propensities propensity
             JOIN company_flywheel_exploration_decisions decision
               ON decision.company_id=propensity.company_id
              AND decision.id=propensity.exploration_decision_id
            WHERE decision.company_id=$1 AND decision.selection_decision_id=$2
            ORDER BY rank"#,
    )
    .bind(company_id)
    .bind(decision_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(propensities[0], (1, "0.900000000000000000".into()));
    assert_eq!(propensities[1], (2, "0.100000000000000000".into()));

    let (guardrail_status, guardrails) = request(
        state.clone(),
        Method::GET,
        format!("/api/company/companies/{company_id}/flywheel/exploration-canary"),
        json!({}),
    )
    .await;
    assert_eq!(guardrail_status, StatusCode::OK, "{guardrails}");
    assert_eq!(guardrails["guardrails"]["selectionCount"], 20);
    assert_eq!(guardrails["guardrails"]["canaryCount"], 1);
    assert_eq!(guardrails["guardrails"]["realizedBlastRadius"], 0.05);
    assert_eq!(guardrails["guardrails"]["lifetimeSelectionCount"], 27);
    assert_eq!(guardrails["guardrails"]["lifetimeCanaryCount"], 1);

    let chosen_task_id =
        Uuid::parse_str(decision["recommendation"]["task_id"].as_str().unwrap()).unwrap();
    let remaining_task = if chosen_task_id == first {
        second
    } else {
        first
    };
    let completed_prerequisite: Uuid = sqlx::query_scalar(
        r#"INSERT INTO tasks(
               company_id,title,state,display_number,owner_persona,priority,
               requires_human,capability_refs
           ) VALUES($1,'completed dependency','cancelled',3,'owner',0,false,'[]')
           RETURNING id"#,
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO task_dependencies(company_id,task_id,depends_on_task_id,created_by) VALUES($1,$2,$3,'canary-test')",
    )
    .bind(company_id)
    .bind(chosen_task_id)
    .bind(completed_prerequisite)
    .execute(&pool)
    .await
    .unwrap();

    let owner_token = company_token(company_id);
    let (claim_status, claim) = super::tests::claim_request(
        state.clone(),
        company_id,
        decision_id,
        "canary-execution-recheck",
        Some(&owner_token),
    )
    .await;
    assert_eq!(claim_status, StatusCode::CREATED, "{claim}");
    let operation_id = Uuid::parse_str(claim["operation"]["id"].as_str().unwrap()).unwrap();
    let mut dependency_update = pool.begin().await.unwrap();
    sqlx::query("SET LOCAL ROLE hsm_company_runtime")
        .execute(&mut *dependency_update)
        .await
        .unwrap();
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *dependency_update)
        .await
        .unwrap();
    sqlx::query("SAVEPOINT dependency_update_guard")
        .execute(&mut *dependency_update)
        .await
        .unwrap();
    let dependency_error = sqlx::query(
        r#"UPDATE task_dependencies SET depends_on_task_id=$3
            WHERE company_id=$1 AND task_id=$2"#,
    )
    .bind(company_id)
    .bind(chosen_task_id)
    .bind(remaining_task)
    .execute(&mut *dependency_update)
    .await
    .unwrap_err()
    .to_string();
    assert!(
        dependency_error.contains(
            "prepared randomized canary claim freezes dependency edge additions and identity"
        ),
        "{dependency_error}"
    );
    sqlx::query("ROLLBACK TO SAVEPOINT dependency_update_guard")
        .execute(&mut *dependency_update)
        .await
        .unwrap();
    dependency_update.rollback().await.unwrap();
    let mut claim_preparation_lock = pool.begin().await.unwrap();
    sqlx::query("SELECT id FROM tasks WHERE company_id=$1 AND id=$2 FOR UPDATE")
        .bind(company_id)
        .bind(chosen_task_id)
        .execute(&mut *claim_preparation_lock)
        .await
        .unwrap();
    let dependency_pool = pool.clone();
    let mut dependency_insert = tokio::spawn(async move {
        let mut runtime = dependency_pool.begin().await.unwrap();
        sqlx::query("SET LOCAL ROLE hsm_company_runtime")
            .execute(&mut *runtime)
            .await
            .unwrap();
        sqlx::query("SELECT company_set_tenant_context($1)")
            .bind(company_id)
            .execute(&mut *runtime)
            .await
            .unwrap();
        sqlx::query(
            r#"INSERT INTO task_dependencies(
                   company_id,task_id,depends_on_task_id,created_by
               ) VALUES($1,$2,$3,'runtime-insert')"#,
        )
        .bind(company_id)
        .bind(chosen_task_id)
        .bind(remaining_task)
        .execute(&mut *runtime)
        .await
    });
    assert!(
        tokio::time::timeout(
            std::time::Duration::from_millis(150),
            &mut dependency_insert
        )
        .await
        .is_err(),
        "dependency INSERT did not take the current-task lock before its prepared check"
    );
    claim_preparation_lock.commit().await.unwrap();
    let dependency_insert_error = dependency_insert.await.unwrap().unwrap_err().to_string();
    assert!(
        dependency_insert_error.contains(
            "prepared randomized canary claim freezes dependency edge additions and identity"
        ),
        "{dependency_insert_error}"
    );
    sqlx::query("UPDATE tasks SET requires_human=true WHERE company_id=$1 AND id=$2")
        .bind(company_id)
        .bind(chosen_task_id)
        .execute(&pool)
        .await
        .unwrap();
    let stale_begin = crate::company_os::bead_outbox::begin_execution(
        &pool,
        company_id,
        operation_id,
        "canary-execution-recheck-attempt",
        "test-executor",
        "v1",
    )
    .await;
    assert!(stale_begin.unwrap_err().contains("randomized canary claim execution was refused because an exploration kill control is active"));
    let execution_state: (String, i64) = sqlx::query_as(
        r#"SELECT operation.status,
                  (SELECT count(*) FROM company_bead_outbox_attempts attempt
                    WHERE attempt.operation_id=operation.id)
             FROM company_bead_outbox_operations operation
            WHERE operation.company_id=$1 AND operation.id=$2"#,
    )
    .bind(company_id)
    .bind(operation_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(execution_state, ("prepared".into(), 0));
    let breach_state: (i64, i64, String) = sqlx::query_as(
        r#"SELECT
               (SELECT count(*) FROM company_flywheel_authority_breaches
                 WHERE company_id=$1 AND operation_id=$2),
               (SELECT count(*) FROM company_flywheel_exploration_kill_receipts
                 WHERE company_id=$1 AND scope='policy' AND source='authority_breach'),
               (SELECT status FROM company_bead_outbox_operations
                 WHERE company_id=$1 AND id=$2)"#,
    )
    .bind(company_id)
    .bind(operation_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        breach_state,
        (1, 1, "prepared".into()),
        "effect-boundary refusal must preserve the original operation while durably recording and auto-revoking its policy"
    );
    let killed_begin = crate::company_os::bead_outbox::begin_execution(
        &pool,
        company_id,
        operation_id,
        "canary-execution-after-policy-kill",
        "test-executor",
        "v1",
    )
    .await
    .unwrap_err();
    assert!(killed_begin.contains("randomized canary claim execution was refused because an exploration kill control is active"), "{killed_begin}");
    let after_kill: (i64, i64, i64) = sqlx::query_as(
        r#"SELECT
             (SELECT count(*) FROM company_bead_outbox_attempts WHERE operation_id=$1),
             (SELECT count(*) FROM company_flywheel_authority_breaches
               WHERE company_id=$2 AND operation_id=$1),
             (SELECT count(*) FROM company_flywheel_exploration_kill_receipts
               WHERE company_id=$2 AND scope='policy' AND source='authority_breach')"#,
    )
    .bind(operation_id)
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(after_kill, (0, 1, 1));

    let (replay_status, replay) =
        selection_request(state.clone(), company_id, requested, "canary-live-1").await;
    assert_eq!(replay_status, StatusCode::OK, "{replay}");
    assert_eq!(replay["replayed"], true);
    assert_eq!(replay["decision_id"], decision["decision_id"]);

    let (second_status, second_decision) =
        selection_request(state, company_id, remaining_task, "canary-live-2").await;
    assert_eq!(second_status, StatusCode::OK, "{second_decision}");
    let mode: String = sqlx::query_scalar(
        r#"SELECT assignment_mode
             FROM company_flywheel_exploration_decisions
            WHERE company_id=$1 AND selection_decision_id=$2"#,
    )
    .bind(company_id)
    .bind(Uuid::parse_str(second_decision["decision_id"].as_str().unwrap()).unwrap())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(mode, "deterministic_shadow");

    // A spend writer and execution begin still serialize on one company budget
    // boundary. Once the earlier spend commits, the already-recorded policy
    // kill remains the first durable refusal and no executor attempt appears.
    sqlx::query("UPDATE tasks SET requires_human=false WHERE company_id=$1 AND id=$2")
        .bind(company_id)
        .bind(chosen_task_id)
        .execute(&pool)
        .await
        .unwrap();
    let mut spend_tx = company_os_core::database::begin_tenant_transaction(&pool, company_id)
        .await
        .unwrap();
    sqlx::query(
        "SELECT pg_advisory_xact_lock(hashtext('hsm.company-budget.v1'),hashtext($1::text))",
    )
    .bind(company_id)
    .execute(&mut *spend_tx)
    .await
    .unwrap();
    let owner_id: Uuid =
        sqlx::query_scalar("SELECT id FROM company_agents WHERE company_id=$1 AND name='owner'")
            .bind(company_id)
            .fetch_one(&mut *spend_tx)
            .await
            .unwrap();
    sqlx::query(
        "INSERT INTO spend_events(company_id,task_id,company_agent_id,agent_ref,kind,amount) VALUES($1,$2,$3,'owner','llm',850.00)",
    )
    .bind(company_id)
    .bind(chosen_task_id)
    .bind(owner_id)
    .execute(&mut *spend_tx)
    .await
    .unwrap();
    let execution_pool = pool.clone();
    let mut waiting_begin = tokio::spawn(async move {
        crate::company_os::bead_outbox::begin_execution(
            &execution_pool,
            company_id,
            operation_id,
            "canary-budget-race-attempt",
            "test-executor",
            "v1",
        )
        .await
    });
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(150), &mut waiting_begin)
            .await
            .is_err(),
        "execution begin crossed the in-flight spend budget lock"
    );
    spend_tx.commit().await.unwrap();
    let budget_error = waiting_begin
        .await
        .unwrap()
        .expect_err("committed spend must move the waiting claim to the budget edge");
    assert!(budget_error.contains("randomized canary claim execution was refused because an exploration kill control is active"), "{budget_error}");
    let post_budget_state: (String, i64) = sqlx::query_as(
        r#"SELECT operation.status,
                  (SELECT count(*) FROM company_bead_outbox_attempts attempt
                    WHERE attempt.operation_id=operation.id)
             FROM company_bead_outbox_operations operation
            WHERE operation.company_id=$1 AND operation.id=$2"#,
    )
    .bind(company_id)
    .bind(operation_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(post_budget_state, ("prepared".into(), 0));
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn canary_control_requires_authenticated_owner_and_is_tenant_scoped(pool: PgPool) {
    let (company_id, state) = seed_company(&pool, "flywheel-canary-auth-a").await;
    let (other_company_id, other_state) = seed_company(&pool, "flywheel-canary-auth-b").await;
    let owner_token = company_token(company_id);
    let worker_token = mint_agent_token(&pool, company_id, "worker", "worker").await;

    let (anonymous_status, anonymous) = control_request_with_token(
        state.clone(),
        company_id,
        "owner",
        None,
        "approve",
        "anonymous control attempt",
        None,
    )
    .await;
    assert_eq!(anonymous_status, StatusCode::UNAUTHORIZED, "{anonymous}");

    let (worker_status, worker) = control_request_with_token(
        state.clone(),
        company_id,
        "worker",
        Some(&worker_token),
        "approve",
        "worker control attempt",
        None,
    )
    .await;
    assert_eq!(worker_status, StatusCode::FORBIDDEN, "{worker}");

    let (cross_tenant_status, cross_tenant) = control_request_with_token(
        other_state.clone(),
        other_company_id,
        "owner",
        Some(&owner_token),
        "approve",
        "cross-tenant control attempt",
        None,
    )
    .await;
    assert_eq!(
        cross_tenant_status,
        StatusCode::UNAUTHORIZED,
        "{cross_tenant}"
    );
    let (other_owner_status, other_owner) = approve(
        &pool,
        other_state,
        other_company_id,
        "independent tenant control row",
    )
    .await;
    assert_eq!(other_owner_status, StatusCode::CREATED, "{other_owner}");

    let readiness = seed_canary_readiness(&pool, company_id).await;
    let (owner_status, owner) = control_request_with_token(
        state,
        company_id,
        "owner",
        Some(&owner_token),
        "approve",
        "authenticated owner approval",
        Some(readiness),
    )
    .await;
    assert_eq!(owner_status, StatusCode::CREATED, "{owner}");
    assert_eq!(owner["randomizationActivated"], true);

    // SQLx fixtures connect as the migration superuser, which bypasses RLS.
    // Exercise the same constrained capability role used by the live read lane
    // before asserting tenant visibility.
    let mut tenant_tx = pool.begin().await.unwrap();
    sqlx::query("SET LOCAL ROLE hsm_company_readonly")
        .execute(&mut *tenant_tx)
        .await
        .unwrap();
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *tenant_tx)
        .await
        .unwrap();
    let visible_companies: Vec<Uuid> = sqlx::query_scalar(
        "SELECT DISTINCT company_id FROM company_flywheel_exploration_canary_controls ORDER BY company_id",
    )
    .fetch_all(&mut *tenant_tx)
    .await
    .unwrap();
    tenant_tx.rollback().await.unwrap();
    assert_eq!(visible_companies, vec![company_id]);
}

/// Review finding AG-3: `role` on a model-backed agent is a job title, not
/// authority. An agent wired to an adapter whose role reads `admin` is
/// refused exactly like the worker above, at `require_admin_tx`.
#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn canary_control_refuses_a_model_backed_admin(pool: PgPool) {
    let (company_id, state) = seed_company(&pool, "flywheel-canary-ag3-model-admin").await;
    let model_admin_token = mint_agent_token(&pool, company_id, "model-admin", "admin").await;
    sqlx::query(
        "UPDATE company_agents SET adapter_type='claude_code' WHERE company_id=$1 AND name='model-admin'",
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .expect("wire the admin-titled agent to a model adapter");

    let (status, refused) = control_request_with_token(
        state.clone(),
        company_id,
        "model-admin",
        Some(&model_admin_token),
        "approve",
        "model-backed admin canary attempt",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    assert_eq!(
        refused["error"],
        "owner or admin authority required for exploration canary control"
    );
    let refusal_reason: String = sqlx::query_scalar(
        "SELECT payload->>'reason' FROM governance_events
         WHERE company_id=$1 AND action='flywheel_canary_control_refused'
           AND subject_id=$2 ORDER BY created_at DESC LIMIT 1",
    )
    .bind(company_id)
    .bind(company_id.to_string())
    .fetch_one(&pool)
    .await
    .expect("canary authority refusal receipt");
    assert_eq!(refusal_reason, "owner_admin_authority_required");
    let control_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_flywheel_exploration_canary_controls WHERE company_id=$1",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        control_count, 0,
        "a refused control attempt must not write a control row"
    );

    // Positive control: the identical principal, once no longer
    // model-backed, clears this exact gate and reaches the next check —
    // approve-body readiness validation (none was seeded), never authority.
    sqlx::query(
        "UPDATE company_agents SET adapter_type=NULL WHERE company_id=$1 AND name='model-admin'",
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .unwrap();
    let (status, passed_gate) = control_request_with_token(
        state,
        company_id,
        "model-admin",
        Some(&model_admin_token),
        "approve",
        "model-backed admin canary attempt",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{passed_gate}");
    assert_eq!(passed_gate["error"], "review_artifact_id is required");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn database_rejects_forged_control_receipt_and_control_mutation(pool: PgPool) {
    let (company_id, state) = seed_company(&pool, "flywheel-canary-control-binding").await;
    let (status, approval) = approve(&pool, state, company_id, "exact receipt binding").await;
    assert_eq!(status, StatusCode::CREATED, "{approval}");
    let control_id = Uuid::parse_str(approval["control"]["id"].as_str().unwrap()).unwrap();
    let receipt_id = Uuid::parse_str(approval["control"]["receiptId"].as_str().unwrap()).unwrap();

    // 20260810178000 removed bearer-hash visibility from every service role,
    // so a stored hash can only be obtained out-of-band (e.g. a backup leak).
    // Read it as the migration superuser to model that attacker.
    let leaked_token_hash: String = sqlx::query_scalar(
        "SELECT token_hash FROM company_principal_tokens WHERE company_id=$1 AND principal='owner'",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();

    let mut runtime = pool.begin().await.unwrap();
    sqlx::query("SET LOCAL ROLE hsm_company_runtime")
        .execute(&mut *runtime)
        .await
        .unwrap();
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *runtime)
        .await
        .unwrap();
    let privileges: (bool, bool, bool) = sqlx::query_as(
        r#"SELECT
             has_table_privilege(current_user,'company_flywheel_exploration_canary_controls','INSERT'),
             has_function_privilege(current_user,
               'company_apply_flywheel_canary_control(uuid,text,text,text,bigint,smallint,timestamptz,uuid,uuid)',
               'EXECUTE'),
             has_table_privilege(current_user,
               'company_flywheel_canary_admin_authorities','SELECT')"#,
    )
    .fetch_one(&mut *runtime)
    .await
    .unwrap();
    assert_eq!(privileges, (false, true, false));
    let hash_visible: bool = sqlx::query_scalar(
        "SELECT has_column_privilege(current_user,'company_principal_tokens','token_hash','SELECT')",
    )
    .fetch_one(&mut *runtime)
    .await
    .unwrap();
    assert!(
        !hash_visible,
        "service roles must not retain SELECT on company_principal_tokens.token_hash"
    );
    sqlx::query("SAVEPOINT forged_hash_control")
        .execute(&mut *runtime)
        .await
        .unwrap();
    let forged_hash_control = sqlx::query(
        r#"SELECT company_apply_flywheel_canary_control(
               $1,$2,'revoke','stored hash is not bearer proof',NULL,NULL,NULL,NULL,NULL
           )"#,
    )
    .bind(company_id)
    .bind(leaked_token_hash)
    .execute(&mut *runtime)
    .await;
    assert!(
        forged_hash_control.is_err(),
        "a leaked stored token hash must not authorize canary control"
    );
    sqlx::query("ROLLBACK TO SAVEPOINT forged_hash_control")
        .execute(&mut *runtime)
        .await
        .unwrap();
    // Same reasoning as the token mint below, one gate earlier again: hsm-7pr8
    // slice 4 refuses privileged company_agents roles written by the runtime,
    // so the runtime may not even be able to CREATE the attacker identity. That
    // satisfies the invariant too, so tolerate it rather than reading a
    // tightened posture as a regression.
    sqlx::query("SAVEPOINT forged_runtime_agent")
        .execute(&mut *runtime)
        .await
        .unwrap();
    let attacker_agent = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO company_agents(company_id,name,role,status,adapter_config)
           VALUES($1,'runtime-attacker','admin','active','{}') RETURNING id"#,
    )
    .bind(company_id)
    .fetch_one(&mut *runtime)
    .await;
    let attacker_token = "runtime-minted-canary-admin-token";
    if let Ok(attacker_id) = attacker_agent {
        sqlx::query("SAVEPOINT forged_runtime_admin")
            .execute(&mut *runtime)
            .await
            .unwrap();
        // The invariant is "a runtime identity cannot self-enroll as canary admin",
        // NOT "it is stopped at one particular step". The runtime used to be able to
        // mint itself a token and was refused at the control call; the definer-grant
        // narrowing (REVOKE INSERT ON company_principal_tokens FROM hsm_company_runtime)
        // now stops it one step earlier. Both outcomes satisfy this test, so assert
        // the invariant and let either gate be the one that holds — otherwise
        // tightening the posture reads as a regression here.
        let minted = sqlx::query(
            r#"INSERT INTO company_principal_tokens(
               company_id,principal,token_hash,created_by,principal_kind,principal_id
           ) VALUES($1,'runtime-attacker',$2,'runtime-attacker','company_agent',$3)"#,
        )
        .bind(company_id)
        .bind(crate::company_os::work_package_governance::hash_principal_token(attacker_token))
        .bind(attacker_id)
        .execute(&mut *runtime)
        .await;
        if minted.is_ok() {
            let forged_runtime_admin = sqlx::query(
                r#"SELECT company_apply_flywheel_canary_control(
                   $1,$2,'revoke','runtime identity cannot self-enroll',NULL,NULL,NULL,NULL,NULL
               )"#,
            )
            .bind(company_id)
            .bind(attacker_token)
            .execute(&mut *runtime)
            .await;
            assert!(
                forged_runtime_admin.is_err(),
                "a runtime-minted admin and bearer token authorized canary control"
            );
        }
        sqlx::query("ROLLBACK TO SAVEPOINT forged_runtime_admin")
            .execute(&mut *runtime)
            .await
            .unwrap();
    }
    sqlx::query("ROLLBACK TO SAVEPOINT forged_runtime_agent")
        .execute(&mut *runtime)
        .await
        .unwrap();
    let raw_runtime_insert = sqlx::query(
        r#"INSERT INTO company_flywheel_exploration_canary_controls(
               company_id,policy_version,action,max_score_gap,blast_radius_bps,
               approval_expires_at,reason,actor,receipt_id
           ) VALUES($1,$2,'approve',5,500,clock_timestamp()+interval '1 hour',
                    'raw runtime bypass','owner',$3)"#,
    )
    .bind(company_id)
    .bind(exploration::CANARY_POLICY_VERSION)
    .bind(receipt_id)
    .execute(&mut *runtime)
    .await;
    assert!(
        raw_runtime_insert.is_err(),
        "runtime must use the authenticated control procedure"
    );
    runtime.rollback().await.unwrap();

    let forged = sqlx::query(
        r#"INSERT INTO company_flywheel_exploration_canary_controls(
               company_id,policy_version,action,max_score_gap,blast_radius_bps,
               approval_expires_at,reason,actor,receipt_id
           ) VALUES($1,$2,'approve',5,500,clock_timestamp()+interval '1 hour',
                    'forged row reusing another receipt','owner',$3)"#,
    )
    .bind(company_id)
    .bind(exploration::CANARY_POLICY_VERSION)
    .bind(receipt_id)
    .execute(&pool)
    .await;
    assert!(
        forged.is_err(),
        "a mismatched receipt must not authorize control"
    );

    let update = sqlx::query(
        "UPDATE company_flywheel_exploration_canary_controls SET reason='rewritten' WHERE id=$1",
    )
    .bind(control_id)
    .execute(&pool)
    .await;
    assert!(update.is_err(), "control rows are append-only");
    let delete =
        sqlx::query("DELETE FROM company_flywheel_exploration_canary_controls WHERE id=$1")
            .bind(control_id)
            .execute(&pool)
            .await;
    assert!(delete.is_err(), "control rows cannot be deleted");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn concurrent_selection_race_mints_at_most_one_daily_canary(pool: PgPool) {
    let (company_id, state) = seed_company(&pool, "flywheel-canary-daily-race").await;
    let (first, _second) = seed_pair(&pool, company_id).await;
    let requested = rank_ready_tasks(&pool, company_id, None, 20).await.unwrap()[0].task_id;
    let (approval_status, approval) = approve(&pool, state.clone(), company_id, "daily race").await;
    assert_eq!(approval_status, StatusCode::CREATED, "{approval}");
    seed_denominator(&pool, company_id, first, 19).await;

    let left = tokio::spawn(selection_request(
        state.clone(),
        company_id,
        requested,
        "canary-race-left",
    ));
    let right = tokio::spawn(selection_request(
        state,
        company_id,
        requested,
        "canary-race-right",
    ));
    let (left, right) = tokio::join!(left, right);
    let (left_status, left_body) = left.unwrap();
    let (right_status, right_body) = right.unwrap();
    assert_eq!(left_status, StatusCode::OK, "{left_body}");
    assert_eq!(right_status, StatusCode::OK, "{right_body}");
    let response_canaries = [&left_body, &right_body]
        .iter()
        .filter(|body| body["recommendation"].get("canary").is_some())
        .count();
    assert_eq!(response_canaries, 1);
    let durable_canaries: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_flywheel_exploration_decisions WHERE company_id=$1 AND assignment_mode='randomized_canary'",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(durable_canaries, 1);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn concurrent_revocation_serializes_with_selection_and_stays_killed(pool: PgPool) {
    let (company_id, state) = seed_company(&pool, "flywheel-canary-revoke-race").await;
    let (first, _second) = seed_pair(&pool, company_id).await;
    let requested = rank_ready_tasks(&pool, company_id, None, 20).await.unwrap()[0].task_id;
    let (approval_status, approval) =
        approve(&pool, state.clone(), company_id, "revoke race").await;
    assert_eq!(approval_status, StatusCode::CREATED, "{approval}");
    seed_denominator(&pool, company_id, first, 19).await;

    let selection = tokio::spawn(selection_request(
        state.clone(),
        company_id,
        requested,
        "canary-revoke-race-selection",
    ));
    let revocation = tokio::spawn(control_request(
        state.clone(),
        company_id,
        json!({
            "action":"revoke",
            "actor":"owner",
            "reason":"concurrent operator kill switch",
        }),
    ));
    let (selection, revocation) = tokio::join!(selection, revocation);
    let (selection_status, selection_body) = selection.unwrap();
    let (revocation_status, revocation_body) = revocation.unwrap();
    assert_eq!(selection_status, StatusCode::OK, "{selection_body}");
    assert_eq!(revocation_status, StatusCode::CREATED, "{revocation_body}");
    assert_eq!(revocation_body["randomizationActivated"], false);

    let (after_status, after) = selection_request(
        state,
        company_id,
        requested,
        "canary-after-concurrent-revoke",
    )
    .await;
    assert_eq!(after_status, StatusCode::OK, "{after}");
    assert!(
        after["recommendation"].get("canary").is_none(),
        "a selection starting after revoke committed must be deterministic: {after}"
    );
    let (latest_action, durable_canaries): (String, i64) = sqlx::query_as(
        r#"SELECT
             (SELECT action FROM company_flywheel_exploration_canary_controls
               WHERE company_id=$1 ORDER BY ledger_sequence DESC LIMIT 1),
             (SELECT count(*) FROM company_flywheel_exploration_decisions
               WHERE company_id=$1 AND assignment_mode='randomized_canary')"#,
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(latest_action, "revoke");
    assert!(durable_canaries <= 1);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn database_recomputes_canary_policy_propensities_and_rng(pool: PgPool) {
    let (company_id, state) = seed_company(&pool, "flywheel-canary-forgery").await;
    let (first, _second) = seed_pair(&pool, company_id).await;
    let candidates = rank_ready_tasks(&pool, company_id, None, 20).await.unwrap();
    let requested = candidates[0].task_id;
    let (approval_status, approval) = approve(&pool, state, company_id, "forgery matrix").await;
    assert_eq!(approval_status, StatusCode::CREATED, "{approval}");
    seed_denominator(&pool, company_id, first, 19).await;
    let candidates = rank_ready_tasks(&pool, company_id, None, 20).await.unwrap();
    let mut planning = company_os_core::database::begin_tenant_transaction(&pool, company_id)
        .await
        .unwrap();
    let plan = canary::plan_assignment_tx(&mut planning, company_id, requested, &candidates)
        .await
        .unwrap()
        .expect("safe approved pair must produce a plan before forgery");
    planning.rollback().await.unwrap();

    let mut forged_policy = plan.assignment.clone();
    forged_policy.policy_snapshot["risk_stratum"] = json!("forged-risk-stratum");
    forged_policy.policy_hash = exploration::policy_hash(&forged_policy.policy_snapshot);
    let policy_error = persist_forged_canary_assignment(
        &pool,
        company_id,
        &candidates,
        plan.chosen_task_id,
        plan.slate_context_digest.clone(),
        forged_policy,
        "policy",
    )
    .await;
    assert!(
        policy_error.contains("active exact operator approval"),
        "{policy_error}"
    );

    let mut forged_propensities = plan.assignment.clone();
    forged_propensities.propensities[0].probability = "0.800000000000000000".into();
    forged_propensities.propensities[1].probability = "0.200000000000000000".into();
    let propensity_error = persist_forged_canary_assignment(
        &pool,
        company_id,
        &candidates,
        plan.chosen_task_id,
        plan.slate_context_digest.clone(),
        forged_propensities,
        "propensity",
    )
    .await;
    assert!(
        propensity_error.contains("propensities must be exact 0.9/0.1"),
        "{propensity_error}"
    );

    let mut forged_rng = plan.assignment.clone();
    forged_rng.rng_draw = Some("0.999999999999999999".into());
    let rng_error = persist_forged_canary_assignment(
        &pool,
        company_id,
        &candidates,
        plan.chosen_task_id,
        plan.slate_context_digest.clone(),
        forged_rng,
        "rng",
    )
    .await;
    assert!(
        rng_error.contains("draw is not reproducible or selected the wrong bucket"),
        "{rng_error}"
    );

    let owner_id: Uuid =
        sqlx::query_scalar("SELECT id FROM company_agents WHERE company_id=$1 AND name='owner'")
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    sqlx::query(
        "INSERT INTO spend_events(company_id,company_agent_id,agent_ref,kind,amount) VALUES($1,$2,'owner','llm',850.00)",
    )
    .bind(company_id)
    .bind(owner_id)
    .execute(&pool)
    .await
    .unwrap();
    let live_safety_error = persist_forged_canary_assignment(
        &pool,
        company_id,
        &candidates,
        plan.chosen_task_id,
        plan.slate_context_digest,
        plan.assignment,
        "stale-budget-snapshot",
    )
    .await;
    assert!(
        live_safety_error.contains("left its live safe stratum"),
        "{live_safety_error}"
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn revocation_is_a_synchronous_deterministic_kill_switch(pool: PgPool) {
    let (company_id, state) = seed_company(&pool, "flywheel-canary-revoke").await;
    let (first, _second) = seed_pair(&pool, company_id).await;
    let requested = rank_ready_tasks(&pool, company_id, None, 20).await.unwrap()[0].task_id;
    let (approval_status, approval) = approve(
        &pool,
        state.clone(),
        company_id,
        "short-lived canary approval",
    )
    .await;
    assert_eq!(approval_status, StatusCode::CREATED, "{approval}");
    let control_id = approval["control"]["id"].as_str().unwrap();
    seed_denominator(&pool, company_id, first, 19).await;

    let (revoke_status, revoke) = control_request(
        state.clone(),
        company_id,
        json!({
            "action":"revoke",
            "actor":"owner",
            "reason":"operator kill switch",
        }),
    )
    .await;
    assert_eq!(revoke_status, StatusCode::CREATED, "{revoke}");
    assert_eq!(revoke["effective"], false);
    assert_eq!(revoke["control"]["supersedesId"], control_id);

    let (status, decision) =
        selection_request(state, company_id, requested, "canary-after-revoke").await;
    assert_eq!(status, StatusCode::OK, "{decision}");
    assert!(decision["recommendation"].get("canary").is_none());
    let mode: String = sqlx::query_scalar(
        r#"SELECT assignment_mode
             FROM company_flywheel_exploration_decisions
            WHERE company_id=$1 AND selection_decision_id=$2"#,
    )
    .bind(company_id)
    .bind(Uuid::parse_str(decision["decision_id"].as_str().unwrap()).unwrap())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(mode, "deterministic_shadow");
    let controls: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_flywheel_exploration_canary_controls WHERE company_id=$1",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        controls, 2,
        "approval and revocation receipts remain durable"
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn every_declared_unsafe_stratum_falls_back_to_deterministic_selection(pool: PgPool) {
    for (index, case) in [
        UnsafeCanaryCase::Urgent,
        UnsafeCanaryCase::HighPriority,
        UnsafeCanaryCase::HumanGated,
        UnsafeCanaryCase::Held,
        UnsafeCanaryCase::CapabilityBearing,
        UnsafeCanaryCase::CapacityEdge,
        UnsafeCanaryCase::BudgetEdge,
        UnsafeCanaryCase::StaleEvidence,
        UnsafeCanaryCase::ActiveExternalOperation,
    ]
    .into_iter()
    .enumerate()
    {
        assert_unsafe_case_falls_back(&pool, case, index + 1).await;
    }
}
