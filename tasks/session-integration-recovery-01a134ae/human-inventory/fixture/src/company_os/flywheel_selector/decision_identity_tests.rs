use super::tests::{bead_evidence_request, claim_request, selection_request};
use super::*;
use axum::{
    body::{to_bytes, Body},
    http::{HeaderValue, Method, Request},
};
use tower::ServiceExt;

async fn selection_request_with_principal(
    state: ConsoleState,
    company_id: Uuid,
    body: Value,
    token: &str,
) -> (StatusCode, Value) {
    let mut request = Request::builder()
        .method(Method::POST)
        .uri(format!(
            "/api/company/companies/{company_id}/flywheel/selection-decisions"
        ))
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    request.headers_mut().insert(
        crate::company_os::work_package_governance::PRINCIPAL_TOKEN_HEADER,
        HeaderValue::from_str(token).unwrap(),
    );
    let response = router().with_state(state).oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}

async fn selection_request_without_principal(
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
                    "/api/company/companies/{company_id}/flywheel/selection-decisions"
                ))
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

async fn seed_selection_identity(
    pool: &PgPool,
    slug: &str,
    agent_name: &str,
    bead_id: &str,
) -> (Uuid, Uuid, Uuid, ConsoleState) {
    use crate::company_os::bead_correlation::link_bead_to_task;

    let company_id: Uuid =
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
            .bind(slug)
            .fetch_one(pool)
            .await
            .expect("seed decision identity company");
    sqlx::query(
        "INSERT INTO company_autonomy_policies(company_id,max_concurrent_runs,daily_budget_usd) VALUES($1,2,100)",
    )
    .bind(company_id)
    .execute(pool)
    .await
    .expect("seed decision identity policy");
    let agent_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,status,budget_monthly_cents) VALUES($1,$2,'active',10000) RETURNING id",
    )
    .bind(company_id)
    .bind(agent_name)
    .fetch_one(pool)
    .await
    .expect("seed decision identity agent");
    let task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,display_number,owner_persona) VALUES($1,'Identity task','open',1,$2) RETURNING id",
    )
    .bind(company_id)
    .bind(agent_name)
    .fetch_one(pool)
    .await
    .expect("seed decision identity task");
    link_bead_to_task(pool, company_id, bead_id, task_id, "test", "owner")
        .await
        .expect("link decision identity bead");
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-flywheel-decision-identity"),
        Some(pool.clone()),
    );
    let now = Utc::now();
    let (status, evidence) = bead_evidence_request(
        state.clone(),
        company_id,
        json!({
            "bead_id":bead_id,
            "task_id":task_id,
            "canonical_status":"in_progress",
            "captured_at":now,
            "expires_at":now + chrono::Duration::hours(1),
            "gate_summary":{"all_required_passed":true,"critical":0},
            "capacity_summary":{"agents":1},
            "source_revision":super::tests::test_beads_source_revision(&format!("identity:{bead_id}")),
        }),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{evidence}");
    (company_id, agent_id, task_id, state)
}

async fn seed_agent_token(
    pool: &PgPool,
    company_id: Uuid,
    agent_id: Uuid,
    name: &str,
    token: &str,
) {
    use crate::company_os::work_package_governance::hash_principal_token;

    sqlx::query(
        "INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,$2,$3,'test','company_agent',$4)",
    )
    .bind(company_id)
    .bind(name)
    .bind(hash_principal_token(token))
    .bind(agent_id)
    .execute(pool)
    .await
    .expect("seed decision identity token");
    grant_validation_scope(pool, company_id, name, agent_id).await;
}

/// `record_selection` revalidates through `require_governed_principal_tx`
/// (SCOPE_VALIDATION), and delegation enforcement is fail-closed by default
/// (tbh.1): a live token alone is refused. Grant the scope so these tests
/// exercise the identity rules they exist for rather than stopping at the
/// delegation gate. Same grantor pattern as `seed_selection_test_author` in the
/// sibling test module.
async fn grant_validation_scope(pool: &PgPool, company_id: Uuid, principal: &str, agent_id: Uuid) {
    let grantor_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_agents(company_id,name,role,status)
           VALUES($1,'selection-validation-root','owner','active')
           ON CONFLICT(company_id,name) DO UPDATE SET role='owner',status='active'
           RETURNING id"#,
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .expect("seed decision identity grantor");
    sqlx::query(
        r#"INSERT INTO company_delegations(
               company_id,grantor,grantee,action_scope,expires_at,
               grantor_kind,grantor_id,grantee_kind,grantee_id
           ) VALUES($1,'selection-validation-root',$2,$3,now()+interval '1 hour',
                    'company_agent',$4,'company_agent',$5)
           ON CONFLICT DO NOTHING"#,
    )
    .bind(company_id)
    .bind(principal)
    .bind(crate::company_os::work_package_governance::SCOPE_VALIDATION)
    .bind(grantor_id)
    .bind(agent_id)
    .execute(pool)
    .await
    .expect("grant decision identity validation scope");
}

#[test]
fn selection_author_lifecycle_error_classification_is_narrow() {
    assert!(is_selection_author_lifecycle_error(
        Some("23503"),
        "selection decision author token is not active and identity-bound"
    ));
    assert!(is_selection_author_lifecycle_error(
        Some("23503"),
        "selection decision author principal is not active in this tenant"
    ));
    assert!(!is_selection_author_lifecycle_error(
        Some("23503"),
        "some unrelated foreign key failed"
    ));
    assert!(!is_selection_author_lifecycle_error(
        Some("23514"),
        "selection decision author token is not active and identity-bound"
    ));
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn anonymous_selection_creation_is_rejected_without_side_effects(pool: PgPool) {
    let (company_id, _, task_id, state) = seed_selection_identity(
        &pool,
        "decision-anonymous-author",
        "worker",
        "hsm-decision-anonymous-author",
    )
    .await;

    let (status, body) = selection_request_without_principal(
        state,
        company_id,
        json!({
            "task_id":task_id,
            "agent_ref":"worker",
            "idempotency_key":"decision-anonymous-author",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    // Fail-closed governance fires before the route's own author check, so an
    // anonymous caller never reaches it. The scope guard on record_selection
    // (SCOPE_VALIDATION) is now the first refusal: it demands the principal
    // token itself before any policy lookup.
    assert_eq!(body["error"], "principal token required");
    let decision_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_flywheel_selection_decisions WHERE company_id=$1",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("count anonymous selection side effects");
    assert_eq!(decision_count, 0);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn case_variant_selection_binds_canonical_company_agent_id(pool: PgPool) {
    let (company_id, agent_id, task_id, state) = seed_selection_identity(
        &pool,
        "decision-case-canonical",
        "worker",
        "hsm-decision-case-canonical",
    )
    .await;
    let token = "hsmp_decision_case_canonical";
    seed_agent_token(&pool, company_id, agent_id, "worker", token).await;

    let (selection_status, selection) = selection_request(
        state.clone(),
        company_id,
        json!({
            "task_id":task_id,
            "agent_ref":"WORKER",
            "idempotency_key":"decision-case-canonical",
        }),
    )
    .await;
    assert_eq!(selection_status, StatusCode::OK, "{selection}");
    let decision_id: Uuid = serde_json::from_value(selection["decision_id"].clone()).unwrap();
    let persisted: (Option<String>, Option<Uuid>, Option<String>) = sqlx::query_as(
        "SELECT agent_ref,company_agent_id,requested_agent_ref FROM company_flywheel_selection_decisions WHERE id=$1",
    )
    .bind(decision_id)
    .fetch_one(&pool)
    .await
    .expect("load immutable decision principal");
    assert_eq!(
        persisted,
        (Some("worker".into()), Some(agent_id), Some("WORKER".into()))
    );

    sqlx::query(
        "INSERT INTO company_agents(company_id,name,status,budget_monthly_cents) VALUES($1,'WORKER','active',10000)",
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .expect("seed exact case-colliding agent after decision");
    let (collision_status, collision) = selection_request(
        state.clone(),
        company_id,
        json!({
            "task_id":task_id,
            "agent_ref":"worker",
            "idempotency_key":"decision-case-canonical",
        }),
    )
    .await;
    assert_eq!(collision_status, StatusCode::CONFLICT, "{collision}");
    assert_eq!(
        collision["error"],
        "idempotency_key is bound to a different selection request"
    );

    let (claim_status, claim) = claim_request(
        state.clone(),
        company_id,
        decision_id,
        "decision-case-canonical-claim",
        Some(token),
    )
    .await;
    assert_eq!(claim_status, StatusCode::CREATED, "{claim}");

    sqlx::query("UPDATE company_agents SET name='retired-worker' WHERE id=$1")
        .bind(agent_id)
        .execute(&pool)
        .await
        .expect("rename selected agent after decision");
    let (replay_status, replay) = selection_request(
        state,
        company_id,
        json!({
            "task_id":task_id,
            "agent_ref":"WORKER",
            "idempotency_key":"decision-case-canonical",
        }),
    )
    .await;
    assert_eq!(replay_status, StatusCode::OK, "{replay}");
    assert_eq!(replay["replayed"], true);
    assert_eq!(replay["decision_id"], json!(decision_id));
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn renamed_agent_decision_cannot_be_claimed_by_reused_display_name(pool: PgPool) {
    let (company_id, original_agent_id, task_id, state) = seed_selection_identity(
        &pool,
        "decision-name-reuse",
        "worker",
        "hsm-decision-name-reuse",
    )
    .await;
    let (selection_status, selection) = selection_request(
        state.clone(),
        company_id,
        json!({
            "task_id":task_id,
            "agent_ref":"worker",
            "idempotency_key":"decision-name-reuse",
        }),
    )
    .await;
    assert_eq!(selection_status, StatusCode::OK, "{selection}");
    let decision_id: Uuid = serde_json::from_value(selection["decision_id"].clone()).unwrap();

    sqlx::query("UPDATE company_agents SET name='retired-worker' WHERE id=$1")
        .bind(original_agent_id)
        .execute(&pool)
        .await
        .expect("rename original decision principal");
    let replacement_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,status,budget_monthly_cents) VALUES($1,'worker','active',10000) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("seed replacement display name");
    let replacement_token = "hsmp_decision_name_replacement";
    seed_agent_token(
        &pool,
        company_id,
        replacement_id,
        "worker",
        replacement_token,
    )
    .await;

    let (claim_status, claim) = claim_request(
        state,
        company_id,
        decision_id,
        "decision-name-reuse-claim",
        Some(replacement_token),
    )
    .await;
    assert_eq!(claim_status, StatusCode::FORBIDDEN, "{claim}");
    assert_eq!(
        claim["error"],
        "selection decision belongs to another principal"
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn ambiguous_case_folded_agent_reference_fails_closed(pool: PgPool) {
    let (company_id, _, task_id, state) = seed_selection_identity(
        &pool,
        "decision-case-ambiguous",
        "worker",
        "hsm-decision-case-ambiguous",
    )
    .await;
    sqlx::query(
        "INSERT INTO company_agents(company_id,name,status,budget_monthly_cents) VALUES($1,'WORKER','active',10000)",
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .expect("seed case-fold collision");

    let (status, body) = selection_request(
        state,
        company_id,
        json!({
            "task_id":task_id,
            "agent_ref":"WoRkEr",
            "idempotency_key":"decision-case-ambiguous",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["error"], "active agent not found or ambiguous");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn exact_case_colliding_agents_cannot_share_selection_idempotency_key(pool: PgPool) {
    let (company_id, _, task_id, state) = seed_selection_identity(
        &pool,
        "decision-exact-case-idempotency",
        "worker",
        "hsm-decision-exact-case-idempotency",
    )
    .await;
    sqlx::query(
        "INSERT INTO company_agents(company_id,name,status,budget_monthly_cents) VALUES($1,'WORKER','active',10000)",
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .expect("seed exact case-colliding agent");

    let (first_status, first) = selection_request(
        state.clone(),
        company_id,
        json!({
            "task_id":task_id,
            "agent_ref":"worker",
            "idempotency_key":"decision-exact-case-idempotency",
        }),
    )
    .await;
    assert_eq!(first_status, StatusCode::OK, "{first}");

    let (collision_status, collision) = selection_request(
        state,
        company_id,
        json!({
            "task_id":task_id,
            "agent_ref":"WORKER",
            "idempotency_key":"decision-exact-case-idempotency",
        }),
    )
    .await;
    assert_eq!(collision_status, StatusCode::CONFLICT, "{collision}");
    assert_eq!(
        collision["error"],
        "idempotency_key is bound to a different selection request"
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn owner_identity_prefers_exact_case_and_excludes_ambiguous_fallback(pool: PgPool) {
    let (company_id, _, task_id, _) = seed_selection_identity(
        &pool,
        "decision-owner-case-resolution",
        "worker",
        "hsm-decision-owner-case-resolution",
    )
    .await;
    sqlx::query(
        "INSERT INTO company_agents(company_id,name,status,budget_monthly_cents) VALUES($1,'WORKER','active',10000)",
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .expect("seed case-colliding task owner");

    let exact_lower = rank_ready_tasks(&pool, company_id, None, 20)
        .await
        .expect("rank exact lower-case owner");
    assert_eq!(exact_lower.len(), 1);
    assert_eq!(exact_lower[0].agent_ref.as_deref(), Some("worker"));

    sqlx::query("UPDATE tasks SET owner_persona='WoRkEr' WHERE id=$1")
        .bind(task_id)
        .execute(&pool)
        .await
        .expect("make owner reference case-fold ambiguous");
    assert!(rank_ready_tasks(&pool, company_id, None, 20)
        .await
        .expect("rank ambiguous owner")
        .is_empty());

    sqlx::query("UPDATE tasks SET owner_persona='WORKER' WHERE id=$1")
        .bind(task_id)
        .execute(&pool)
        .await
        .expect("select exact upper-case owner");
    let exact_upper = rank_ready_tasks(&pool, company_id, None, 20)
        .await
        .expect("rank exact upper-case owner");
    assert_eq!(exact_upper.len(), 1);
    assert_eq!(exact_upper[0].agent_ref.as_deref(), Some("WORKER"));
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn owner_identity_ignores_expired_checkout_for_load_and_spend(pool: PgPool) {
    let (company_id, agent_id, task_id, _) = seed_selection_identity(
        &pool,
        "decision-owner-expired-checkout",
        "worker",
        "hsm-decision-owner-expired-checkout",
    )
    .await;
    let stale_agent_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,status,budget_monthly_cents) VALUES($1,'stale-worker','active',10000) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("seed expired checkout principal");
    sqlx::query(
        "UPDATE tasks SET checked_out_by='stale-worker',checked_out_until=now()-interval '1 minute' WHERE id=$1",
    )
    .bind(task_id)
    .execute(&pool)
    .await
    .expect("seed expired checkout");
    sqlx::query(
        "INSERT INTO tasks(company_id,title,state,display_number,owner_persona) VALUES($1,'Active owner work','in_progress',2,'worker')",
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .expect("seed active owner work");
    sqlx::query(
        "INSERT INTO spend_events(company_id,company_agent_id,agent_ref,kind,amount) VALUES($1,$2,'worker','llm',0.50),($1,$3,'stale-worker','llm',0.25)",
    )
    .bind(company_id)
    .bind(agent_id)
    .bind(stale_agent_id)
    .execute(&pool)
    .await
    .expect("seed owner and expired-checkout spend");

    let ranked = rank_ready_tasks(&pool, company_id, None, 20)
        .await
        .expect("rank task with expired checkout");
    assert_eq!(ranked.len(), 1);
    assert_eq!(ranked[0].agent_ref.as_deref(), Some("worker"));
    let load = ranked[0]
        .score_components
        .iter()
        .find(|component| component.name == "agent_load")
        .expect("agent load component");
    assert_eq!(load.value, 1);
    let spend = ranked[0]
        .score_components
        .iter()
        .find(|component| component.name == "agent_monthly_budget_cents")
        .expect("agent monthly budget component");
    assert_eq!(spend.value, 50);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn owner_load_resolves_unique_case_variants_for_owner_and_active_checkout(pool: PgPool) {
    let (company_id, _, _, _) = seed_selection_identity(
        &pool,
        "decision-owner-case-load",
        "worker",
        "hsm-decision-owner-case-load",
    )
    .await;
    sqlx::query(
        r#"INSERT INTO tasks(company_id,title,state,display_number,owner_persona)
           VALUES($1,'Case-varied owner work','in_progress',2,'WORKER')"#,
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .expect("seed uniquely case-varied active owner");
    sqlx::query(
        r#"INSERT INTO tasks(
               company_id,title,state,display_number,checked_out_by,checked_out_until
           ) VALUES(
               $1,'Case-varied checkout work','in_progress',3,'WORKER',
               now()+interval '10 minutes'
           )"#,
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .expect("seed uniquely case-varied active checkout");

    let ranked = rank_ready_tasks(&pool, company_id, None, 20)
        .await
        .expect("rank task against canonical owner identity");
    assert_eq!(ranked.len(), 1);
    let load = ranked[0]
        .score_components
        .iter()
        .find(|component| component.name == "agent_load")
        .expect("agent load component");
    assert_eq!(load.value, 2);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn historical_selection_replay_fails_closed_without_author_identity(pool: PgPool) {
    let (company_id, _, task_id, state) = seed_selection_identity(
        &pool,
        "decision-historical-replay",
        "worker",
        "hsm-decision-historical-replay",
    )
    .await;
    let receipt_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO governance_events(
               company_id,actor,action,subject_type,subject_id,payload,severity,origin
           ) VALUES($1,'operator','authored_flywheel_selection_recorded','task',$2,'{}','info','system')
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(task_id.to_string())
    .fetch_one(&pool)
    .await
    .expect("seed historical selection receipt");
    let mut legacy = pool
        .acquire()
        .await
        .expect("acquire legacy fixture connection");
    sqlx::query("SET session_replication_role=replica")
        .execute(&mut *legacy)
        .await
        .expect("disable user triggers for pre-migration fixture");
    let decision_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_flywheel_selection_decisions(
               company_id,task_id,agent_ref,idempotency_key,selector_version,score,
               score_components,required_skills,matched_skills,capability_fit,
               recommendation,created_by,receipt_id
           ) VALUES(
               $1,$2,'worker','decision-historical-replay','test.selector',1,
               '[]','[]','[]','exact',
               jsonb_build_object('task_id',$2,'agent_ref','worker'),
               'operator',$3
           ) RETURNING id"#,
    )
    .bind(company_id)
    .bind(task_id)
    .bind(receipt_id)
    .fetch_one(&mut *legacy)
    .await
    .expect("seed pre-migration selection decision");
    sqlx::query("SET session_replication_role=origin")
        .execute(&mut *legacy)
        .await
        .expect("restore user triggers after pre-migration fixture");
    drop(legacy);

    let (exact_status, exact) = selection_request(
        state.clone(),
        company_id,
        json!({
            "task_id":task_id,
            "agent_ref":"worker",
            "idempotency_key":"decision-historical-replay",
        }),
    )
    .await;
    assert_eq!(exact_status, StatusCode::CONFLICT, "{exact}");
    assert_eq!(
        exact["error"],
        "historical selection decision cannot be replayed without immutable author identity"
    );

    for agent_ref in [None, Some("WORKER")] {
        let mut request = json!({
            "task_id":task_id,
            "idempotency_key":"decision-historical-replay",
        });
        if let Some(agent_ref) = agent_ref {
            request["agent_ref"] = json!(agent_ref);
        }
        let (status, body) = selection_request(state.clone(), company_id, request).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(body["error"], exact["error"]);
    }
    assert_ne!(decision_id, Uuid::nil());
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn omitted_agent_selection_replays_without_becoming_an_explicit_owner_request(pool: PgPool) {
    let (company_id, agent_id, task_id, state) = seed_selection_identity(
        &pool,
        "decision-omitted-agent-replay",
        "worker",
        "hsm-decision-omitted-agent-replay",
    )
    .await;

    let (first_status, first) = selection_request(
        state.clone(),
        company_id,
        json!({
            "task_id":task_id,
            "idempotency_key":"decision-omitted-agent-replay",
        }),
    )
    .await;
    assert_eq!(first_status, StatusCode::OK, "{first}");
    let decision_id: Uuid = serde_json::from_value(first["decision_id"].clone()).unwrap();
    assert_eq!(first["recommendation"]["agent_ref"], "worker");

    let (initial_replay_status, initial_replay) = selection_request(
        state.clone(),
        company_id,
        json!({
            "task_id":task_id,
            "idempotency_key":"decision-omitted-agent-replay",
        }),
    )
    .await;
    assert_eq!(initial_replay_status, StatusCode::OK, "{initial_replay}");
    assert_eq!(initial_replay["replayed"], true);
    assert_eq!(initial_replay["decision_id"], json!(decision_id));

    let (explicit_status, explicit) = selection_request(
        state.clone(),
        company_id,
        json!({
            "task_id":task_id,
            "agent_ref":"worker",
            "idempotency_key":"decision-omitted-agent-replay",
        }),
    )
    .await;
    assert_eq!(explicit_status, StatusCode::CONFLICT, "{explicit}");
    assert_eq!(
        explicit["error"],
        "idempotency_key is bound to a different selection request"
    );

    sqlx::query("UPDATE company_agents SET name='retired-worker',status='inactive' WHERE id=$1")
        .bind(agent_id)
        .execute(&pool)
        .await
        .expect("retire owner after its advisory decision");
    let (replay_status, replay) = selection_request(
        state,
        company_id,
        json!({
            "task_id":task_id,
            "idempotency_key":"decision-omitted-agent-replay",
        }),
    )
    .await;
    assert_eq!(replay_status, StatusCode::OK, "{replay}");
    assert_eq!(replay["replayed"], true);
    assert_eq!(replay["decision_id"], json!(decision_id));
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn selection_replay_is_bound_to_immutable_author_not_reused_name(pool: PgPool) {
    let (company_id, original_author_id, task_id, state) = seed_selection_identity(
        &pool,
        "decision-author-name-reuse",
        "worker",
        "hsm-decision-author-name-reuse",
    )
    .await;
    let original_token = "hsmp_decision_author_original";
    let rotated_token = "hsmp_decision_author_rotated";
    seed_agent_token(
        &pool,
        company_id,
        original_author_id,
        "worker",
        original_token,
    )
    .await;

    let request = json!({
        "task_id":task_id,
        "agent_ref":"worker",
        "idempotency_key":"decision-author-name-reuse",
    });
    let (created_status, created) = selection_request_with_principal(
        state.clone(),
        company_id,
        request.clone(),
        original_token,
    )
    .await;
    assert_eq!(created_status, StatusCode::OK, "{created}");
    let decision_id: Uuid = serde_json::from_value(created["decision_id"].clone()).unwrap();
    let persisted: (Option<String>, Option<Uuid>, Option<Uuid>) = sqlx::query_as(
        r#"SELECT author_principal_kind,author_principal_id,author_principal_token_id
           FROM company_flywheel_selection_decisions WHERE id=$1"#,
    )
    .bind(decision_id)
    .fetch_one(&pool)
    .await
    .expect("load immutable selection author");
    assert_eq!(persisted.0.as_deref(), Some("company_agent"));
    assert_eq!(persisted.1, Some(original_author_id));
    let original_token_id = persisted
        .2
        .expect("persist original author token generation");
    assert_eq!(created["schema"], "hsm.flywheel.selection_decision.v1");
    assert_eq!(created["advisory_only"], true);
    assert_eq!(created["replayed"], false);
    let receipt_id: Uuid = serde_json::from_value(created["receipt_id"].clone()).unwrap();
    let receipt: (String, SqlxJson<Value>) =
        sqlx::query_as("SELECT actor,payload FROM governance_events WHERE company_id=$1 AND id=$2")
            .bind(company_id)
            .bind(receipt_id)
            .fetch_one(&pool)
            .await
            .expect("load selection author receipt");
    assert_eq!(receipt.0, "worker");
    assert_eq!(
        receipt.1["governance"]["authenticated_principal_kind"],
        "company_agent"
    );
    assert_eq!(
        receipt.1["governance"]["authenticated_principal_id"],
        json!(original_author_id)
    );

    sqlx::query("UPDATE company_agents SET name='renamed-worker' WHERE id=$1")
        .bind(original_author_id)
        .execute(&pool)
        .await
        .expect("rename original selection author");
    let replacement_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,status,budget_monthly_cents) VALUES($1,'worker','active',10000) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("reuse selection author display name");
    let replacement_token = "hsmp_decision_author_replacement";
    seed_agent_token(
        &pool,
        company_id,
        replacement_id,
        "worker",
        replacement_token,
    )
    .await;

    let (replacement_status, replacement) = selection_request_with_principal(
        state.clone(),
        company_id,
        request.clone(),
        replacement_token,
    )
    .await;
    assert_eq!(replacement_status, StatusCode::CONFLICT, "{replacement}");
    assert_eq!(
        replacement["error"],
        "idempotency_key is bound to a different selection author"
    );

    sqlx::query(
        r#"UPDATE company_principal_tokens
           SET status='revoked',revoked_at=clock_timestamp(),revoked_by='test',
               revocation_reason='rotated'
           WHERE company_id=$1 AND id=$2 AND status='active'"#,
    )
    .bind(company_id)
    .bind(original_token_id)
    .execute(&pool)
    .await
    .expect("revoke original selection author token generation");
    let rotated_token_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_principal_tokens(
               company_id,principal,token_hash,created_by,principal_kind,principal_id,rotated_from
           ) VALUES($1,'renamed-worker',$2,'test','company_agent',$3,$4)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(crate::company_os::work_package_governance::hash_principal_token(rotated_token))
    .bind(original_author_id)
    .bind(original_token_id)
    .fetch_one(&pool)
    .await
    .expect("rotate selection author token generation");
    let rotation_lineage: Option<Uuid> =
        sqlx::query_scalar("SELECT rotated_from FROM company_principal_tokens WHERE id=$1")
            .bind(rotated_token_id)
            .fetch_one(&pool)
            .await
            .expect("load rotation lineage");
    assert_eq!(rotation_lineage, Some(original_token_id));

    let (revoked_status, revoked) = selection_request_with_principal(
        state.clone(),
        company_id,
        request.clone(),
        original_token,
    )
    .await;
    assert_eq!(revoked_status, StatusCode::UNAUTHORIZED, "{revoked}");
    assert_eq!(
        revoked["error"],
        // The SCOPE_VALIDATION guard authenticates the token before the
        // route's own author lookup, so its wording is what a caller sees.
        // The refusal is unchanged: 401, no decision written.
        "invalid principal token"
    );

    let (rotated_status, rotated) =
        selection_request_with_principal(state, company_id, request, rotated_token).await;
    assert_eq!(rotated_status, StatusCode::OK, "{rotated}");
    assert_eq!(rotated["replayed"], true);
    assert_eq!(rotated["decision_id"], json!(decision_id));
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn expired_token_and_inactive_author_are_rejected_before_replay(pool: PgPool) {
    use crate::company_os::work_package_governance::hash_principal_token;

    let (company_id, author_id, task_id, state) = seed_selection_identity(
        &pool,
        "decision-author-lifecycle",
        "worker",
        "hsm-decision-author-lifecycle",
    )
    .await;
    let active_token = "hsmp_decision_author_lifecycle_active";
    seed_agent_token(&pool, company_id, author_id, "worker", active_token).await;
    let request = json!({
        "task_id":task_id,
        "agent_ref":"worker",
        "idempotency_key":"decision-author-lifecycle",
    });
    let (created_status, created) =
        selection_request_with_principal(state.clone(), company_id, request.clone(), active_token)
            .await;
    assert_eq!(created_status, StatusCode::OK, "{created}");

    let expired_token = "hsmp_decision_author_lifecycle_expired";
    sqlx::query(
        r#"INSERT INTO company_principal_tokens(
               company_id,principal,token_hash,expires_at,created_by,principal_kind,principal_id
           ) VALUES($1,'worker',$2,clock_timestamp()-interval '1 minute','test','company_agent',$3)"#,
    )
    .bind(company_id)
    .bind(hash_principal_token(expired_token))
    .bind(author_id)
    .execute(&pool)
    .await
    .expect("seed expired selection author token");
    let (expired_status, expired) =
        selection_request_with_principal(state.clone(), company_id, request.clone(), expired_token)
            .await;
    assert_eq!(expired_status, StatusCode::UNAUTHORIZED, "{expired}");
    assert_eq!(
        expired["error"],
        // The SCOPE_VALIDATION guard authenticates the token before the
        // route's own author lookup, so its wording is what a caller sees.
        // The refusal is unchanged: 401, no decision written.
        "invalid principal token"
    );

    sqlx::query("UPDATE company_agents SET status='inactive' WHERE company_id=$1 AND id=$2")
        .bind(company_id)
        .bind(author_id)
        .execute(&pool)
        .await
        .expect("inactivate selection author principal");
    let (inactive_status, inactive) =
        selection_request_with_principal(state, company_id, request, active_token).await;
    assert_eq!(inactive_status, StatusCode::UNAUTHORIZED, "{inactive}");
    assert_eq!(
        inactive["error"],
        // The SCOPE_VALIDATION guard authenticates the token before the
        // route's own author lookup, so its wording is what a caller sees.
        // The refusal is unchanged: 401, no decision written.
        "invalid principal token"
    );
    let decision_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_flywheel_selection_decisions WHERE company_id=$1",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("count lifecycle replay side effects");
    assert_eq!(decision_count, 1);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn database_rejects_identityless_and_cross_tenant_selection_authors(pool: PgPool) {
    let (company_id, author_id, task_id, _) = seed_selection_identity(
        &pool,
        "decision-author-trigger",
        "worker",
        "hsm-decision-author-trigger",
    )
    .await;
    let token = "hsmp_decision_author_trigger";
    seed_agent_token(&pool, company_id, author_id, "worker", token).await;
    let receipt_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO governance_events(
               company_id,actor,action,subject_type,subject_id,payload,severity,origin
           ) VALUES($1,'worker','authored_flywheel_selection_recorded','task',$2,'{}','info','system')
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(task_id.to_string())
    .fetch_one(&pool)
    .await
    .expect("seed trigger selection receipt");

    let identityless = sqlx::query(
        r#"INSERT INTO company_flywheel_selection_decisions(
               company_id,task_id,idempotency_key,selector_version,score,score_components,
               required_skills,matched_skills,capability_fit,recommendation,created_by,receipt_id
           ) VALUES($1,$2,'identityless-trigger','test.selector',1,'[]','[]','[]','exact','{}','worker',$3)"#,
    )
    .bind(company_id)
    .bind(task_id)
    .bind(receipt_id)
    .execute(&pool)
    .await
    .expect_err("identityless selection author must fail closed");
    let sqlx::Error::Database(identityless) = identityless else {
        panic!("identityless rejection was not a database contract error")
    };
    assert_eq!(identityless.code().as_deref(), Some("23514"));
    assert_eq!(
        identityless.message(),
        "new selection decision requires authenticated immutable author identity"
    );

    let foreign_company: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('decision-author-trigger-foreign','foreign') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .expect("seed trigger foreign tenant");
    let foreign_author: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,status) VALUES($1,'foreign-author','active') RETURNING id",
    )
    .bind(foreign_company)
    .fetch_one(&pool)
    .await
    .expect("seed trigger foreign author");
    let foreign_token = "hsmp_decision_author_trigger_foreign";
    seed_agent_token(
        &pool,
        foreign_company,
        foreign_author,
        "foreign-author",
        foreign_token,
    )
    .await;
    let foreign_token_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM company_principal_tokens WHERE company_id=$1 AND token_hash=$2",
    )
    .bind(foreign_company)
    .bind(crate::company_os::work_package_governance::hash_principal_token(foreign_token))
    .fetch_one(&pool)
    .await
    .expect("load trigger foreign token");
    let cross_tenant = sqlx::query(
        r#"INSERT INTO company_flywheel_selection_decisions(
               company_id,task_id,idempotency_key,selector_version,score,score_components,
               required_skills,matched_skills,capability_fit,recommendation,created_by,receipt_id,
               author_principal_kind,author_principal_id,author_principal_token_id
           ) VALUES($1,$2,'cross-tenant-trigger','test.selector',1,'[]','[]','[]','exact','{}',
                    'foreign-author',$3,'company_agent',$4,$5)"#,
    )
    .bind(company_id)
    .bind(task_id)
    .bind(receipt_id)
    .bind(foreign_author)
    .bind(foreign_token_id)
    .execute(&pool)
    .await
    .expect_err("cross-tenant selection author must fail closed");
    let sqlx::Error::Database(cross_tenant) = cross_tenant else {
        panic!("cross-tenant rejection was not a database contract error")
    };
    assert_eq!(cross_tenant.code().as_deref(), Some("23503"));
    assert_eq!(
        cross_tenant.message(),
        "selection decision author token is not active and identity-bound"
    );
    let decision_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_flywheel_selection_decisions WHERE company_id=$1",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("count direct trigger side effects");
    assert_eq!(decision_count, 0);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn selection_author_identity_is_tenant_and_principal_kind_scoped(pool: PgPool) {
    use crate::company_os::work_package_governance::hash_principal_token;

    let (company_id, _, task_id, state) = seed_selection_identity(
        &pool,
        "decision-author-kind",
        "worker",
        "hsm-decision-author-kind",
    )
    .await;
    let shared_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO company_agents(id,company_id,name,status,budget_monthly_cents) VALUES($1,$2,'author','active',10000)",
    )
    .bind(shared_id)
    .bind(company_id)
    .execute(&pool)
    .await
    .expect("seed company-agent author");
    sqlx::query(
        "INSERT INTO agent_bindings(id,company_id,label,runtime_kind,status) VALUES($1,$2,'author','test','active')",
    )
    .bind(shared_id)
    .bind(company_id)
    .execute(&pool)
    .await
    .expect("seed same-UUID binding author");
    let agent_token = "hsmp_decision_kind_agent";
    let binding_token = "hsmp_decision_kind_binding";
    sqlx::query(
        r#"INSERT INTO company_principal_tokens(
               company_id,principal,token_hash,created_by,principal_kind,principal_id
           ) VALUES
               ($1,'author',$2,'test','company_agent',$4),
               ($1,'author',$3,'test','agent_binding',$4)"#,
    )
    .bind(company_id)
    .bind(hash_principal_token(agent_token))
    .bind(hash_principal_token(binding_token))
    .bind(shared_id)
    .execute(&pool)
    .await
    .expect("seed cross-kind author credentials");
    grant_validation_scope(&pool, company_id, "author", shared_id).await;

    let request = json!({
        "task_id":task_id,
        "agent_ref":"worker",
        "idempotency_key":"decision-author-kind",
    });
    let (created_status, created) =
        selection_request_with_principal(state.clone(), company_id, request.clone(), agent_token)
            .await;
    assert_eq!(created_status, StatusCode::OK, "{created}");

    let (cross_kind_status, cross_kind) =
        selection_request_with_principal(state.clone(), company_id, request.clone(), binding_token)
            .await;
    assert_eq!(cross_kind_status, StatusCode::CONFLICT, "{cross_kind}");
    assert_eq!(
        cross_kind["error"],
        "idempotency_key is bound to a different selection author"
    );

    let other_company: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('decision-author-other-tenant','other') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .expect("seed other author tenant");
    let other_author: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,status,budget_monthly_cents) VALUES($1,'author','active',10000) RETURNING id",
    )
    .bind(other_company)
    .fetch_one(&pool)
    .await
    .expect("seed other-tenant author");
    let other_token = "hsmp_decision_other_tenant";
    seed_agent_token(&pool, other_company, other_author, "author", other_token).await;
    let (cross_tenant_status, cross_tenant) =
        selection_request_with_principal(state, company_id, request, other_token).await;
    assert_eq!(
        cross_tenant_status,
        StatusCode::UNAUTHORIZED,
        "{cross_tenant}"
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn temporary_shadow_tables_cannot_bypass_revoked_author_validation(pool: PgPool) {
    let (company_id, author_id, task_id, _) = seed_selection_identity(
        &pool,
        "decision-author-temp-shadow",
        "worker",
        "hsm-decision-author-temp-shadow",
    )
    .await;
    let token = "hsmp_decision_author_temp_shadow";
    seed_agent_token(&pool, company_id, author_id, "worker", token).await;
    let token_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM public.company_principal_tokens WHERE company_id=$1 AND token_hash=$2",
    )
    .bind(company_id)
    .bind(crate::company_os::work_package_governance::hash_principal_token(token))
    .fetch_one(&pool)
    .await
    .expect("load selection author token before revocation");
    sqlx::query(
        r#"UPDATE public.company_principal_tokens
           SET status='revoked',revoked_at=clock_timestamp(),revoked_by='test',
               revocation_reason='temp-shadow-regression'
           WHERE company_id=$1 AND id=$2"#,
    )
    .bind(company_id)
    .bind(token_id)
    .execute(&pool)
    .await
    .expect("revoke real selection author token");
    let receipt_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO public.governance_events(
               company_id,actor,action,subject_type,subject_id,payload,severity,origin
           ) VALUES($1,'worker','authored_flywheel_selection_recorded','task',$2,'{}','info','system')
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(task_id.to_string())
    .fetch_one(&pool)
    .await
    .expect("seed temp-shadow selection receipt");

    let mut transaction = pool.begin().await.expect("begin temp-shadow transaction");
    sqlx::query(
        "CREATE TEMP TABLE company_principal_tokens ON COMMIT DROP AS \
         SELECT * FROM public.company_principal_tokens WITH NO DATA",
    )
    .execute(&mut *transaction)
    .await
    .expect("shadow principal token relation");
    sqlx::query(
        "CREATE TEMP TABLE company_agents ON COMMIT DROP AS \
         SELECT * FROM public.company_agents WITH NO DATA",
    )
    .execute(&mut *transaction)
    .await
    .expect("shadow company agent relation");
    sqlx::query(
        "INSERT INTO pg_temp.company_principal_tokens \
         SELECT * FROM public.company_principal_tokens WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(token_id)
    .execute(&mut *transaction)
    .await
    .expect("copy revoked token into shadow relation");
    sqlx::query(
        "UPDATE pg_temp.company_principal_tokens \
         SET status='active',revoked_at=NULL,revoked_by=NULL,revocation_reason=NULL \
         WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(token_id)
    .execute(&mut *transaction)
    .await
    .expect("forge active token state in shadow relation");
    sqlx::query(
        "INSERT INTO pg_temp.company_agents \
         SELECT * FROM public.company_agents WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(author_id)
    .execute(&mut *transaction)
    .await
    .expect("copy active agent into shadow relation");

    let rejected = sqlx::query(
        r#"INSERT INTO public.company_flywheel_selection_decisions(
               company_id,task_id,idempotency_key,selector_version,score,score_components,
               required_skills,matched_skills,capability_fit,recommendation,created_by,receipt_id,
               author_principal_kind,author_principal_id,author_principal_token_id
           ) VALUES($1,$2,'temp-shadow-trigger','test.selector',1,'[]','[]','[]','exact','{}',
                    'worker',$3,'company_agent',$4,$5)"#,
    )
    .bind(company_id)
    .bind(task_id)
    .bind(receipt_id)
    .bind(author_id)
    .bind(token_id)
    .execute(&mut *transaction)
    .await
    .expect_err("temporary shadow relations must not bypass real token revocation");
    let sqlx::Error::Database(rejected) = rejected else {
        panic!("temp-shadow rejection was not a database contract error")
    };
    assert_eq!(rejected.code().as_deref(), Some("23503"));
    assert_eq!(
        rejected.message(),
        "selection decision author token is not active and identity-bound"
    );
    transaction
        .rollback()
        .await
        .expect("roll back temp-shadow transaction");
}
