use super::*;
use axum::{
    body::{to_bytes, Body},
    http::{Method, Request},
};
use tower::ServiceExt;

#[test]
fn beads_source_revision_requires_two_exact_lowercase_sha256_digests() {
    let valid = format!(
        "beads-snapshot-sha256:{};epoch-sha256:{}",
        "a".repeat(64),
        "b".repeat(64)
    );
    assert!(valid_beads_source_revision(&valid));
    assert!(!valid_beads_source_revision("git:abc;beads:snapshot"));
    assert!(!valid_beads_source_revision(&format!(
        "beads-snapshot-sha256:{};epoch-sha256:{}",
        "A".repeat(64),
        "b".repeat(64)
    )));
    assert!(!valid_beads_source_revision(&format!(
        "beads-snapshot-sha256:{};epoch-sha256:{};extra",
        "a".repeat(64),
        "b".repeat(64)
    )));
}

pub(crate) struct SelectionTestAuthor {
    pub(crate) principal_id: Uuid,
    pub(crate) principal_token_id: Uuid,
    pub(crate) token: String,
}

pub(crate) async fn seed_selection_test_author(
    pool: &PgPool,
    company_id: Uuid,
) -> SelectionTestAuthor {
    let token = format!("hsmp_selection_test_{company_id}");
    let token_hash = crate::company_os::work_package_governance::hash_principal_token(&token);
    let mut tx = pool
        .begin()
        .await
        .expect("begin selection test author seed");
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
        .bind(format!("selection-test-author:{company_id}"))
        .execute(&mut *tx)
        .await
        .expect("lock selection test author seed");
    let principal_id: Uuid = match sqlx::query_scalar(
        "SELECT id FROM company_agents WHERE company_id=$1 AND name='selection-test-author' ORDER BY id LIMIT 1",
    )
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await
    .expect("load selection test author")
    {
        Some(author_id) => author_id,
        None => sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,status,budget_monthly_cents) VALUES($1,'selection-test-author','active',100000) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&mut *tx)
        .await
        .expect("seed selection test author"),
    };
    sqlx::query(
        r#"INSERT INTO company_principal_tokens(
               company_id,principal,token_hash,created_by,principal_kind,principal_id
           ) VALUES($1,'selection-test-author',$2,'test','company_agent',$3)
           ON CONFLICT(token_hash) DO NOTHING"#,
    )
    .bind(company_id)
    .bind(&token_hash)
    .bind(principal_id)
    .execute(&mut *tx)
    .await
    .expect("seed selection test token");
    let principal_token_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM company_principal_tokens WHERE company_id=$1 AND token_hash=$2",
    )
    .bind(company_id)
    .bind(token_hash)
    .fetch_one(&mut *tx)
    .await
    .expect("load selection test token");
    let grantor_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_agents(company_id,name,role,status)
           VALUES($1,'selection-validation-root','owner','active')
           ON CONFLICT(company_id,name) DO UPDATE SET role='owner',status='active'
           RETURNING id"#,
    )
    .bind(company_id)
    .fetch_one(&mut *tx)
    .await
    .expect("seed selection validation grantor");
    sqlx::query(
        r#"INSERT INTO company_delegations(
               company_id,grantor,grantee,action_scope,expires_at,
               grantor_kind,grantor_id,grantee_kind,grantee_id
           ) VALUES($1,'selection-validation-root','selection-test-author',$2,
                    now()+interval '1 hour','company_agent',$3,'company_agent',$4)
           ON CONFLICT DO NOTHING"#,
    )
    .bind(company_id)
    .bind(SCOPE_VALIDATION)
    .bind(grantor_id)
    .bind(principal_id)
    .execute(&mut *tx)
    .await
    .expect("grant selection validation scope");
    tx.commit()
        .await
        .expect("commit selection test author seed");
    SelectionTestAuthor {
        principal_id,
        principal_token_id,
        token,
    }
}

pub(super) fn test_beads_source_revision(label: &str) -> String {
    use sha2::{Digest, Sha256};

    let snapshot = format!(
        "{:x}",
        Sha256::digest(format!("snapshot:{label}").as_bytes())
    );
    let epoch = format!("{:x}", Sha256::digest(format!("epoch:{label}").as_bytes()));
    format!("beads-snapshot-sha256:{snapshot};epoch-sha256:{epoch}")
}

pub(super) async fn selection_request(
    state: ConsoleState,
    company_id: Uuid,
    body: Value,
) -> (StatusCode, Value) {
    let pool = state
        .company_db
        .as_ref()
        .expect("selection tests require Company OS PostgreSQL");
    let author = seed_selection_test_author(pool, company_id).await;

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
                    author.token,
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

pub(super) async fn bead_evidence_request(
    state: ConsoleState,
    company_id: Uuid,
    body: Value,
    authenticated: bool,
) -> (StatusCode, Value) {
    let mut request = Request::builder()
        .method(Method::POST)
        .uri(format!(
            "/api/company/companies/{company_id}/flywheel/bead-evidence"
        ))
        .header("content-type", "application/json");
    if authenticated {
        let pool = state
            .company_db
            .as_ref()
            .expect("bead evidence tests require Company OS PostgreSQL");
        let executor = seed_selection_test_author(pool, company_id).await;
        request = request
            .header("x-hsm-beads-outbox-executor", "test-beads-executor")
            .header(
                crate::company_os::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                executor.token,
            );
    }
    let response = router()
        .with_state(state)
        .oneshot(request.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}

async fn projection_event_request(
    state: ConsoleState,
    company_id: Uuid,
    body: Value,
) -> (StatusCode, Value) {
    let pool = state
        .company_db
        .as_ref()
        .expect("projection event tests require Company OS PostgreSQL");
    let executor = seed_selection_test_author(pool, company_id).await;
    let response = router()
        .with_state(state)
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!(
                    "/api/company/companies/{company_id}/flywheel/projection-reconciliation-events"
                ))
                .header("content-type", "application/json")
                .header("x-hsm-beads-outbox-executor", "test-beads-executor")
                .header(
                    crate::company_os::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                    executor.token,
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

async fn projection_health_request(state: ConsoleState, company_id: Uuid) -> Value {
    let response = router()
        .with_state(state)
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/company/companies/{company_id}/flywheel/projection-health"
                ))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

pub(super) async fn claim_request(
    state: ConsoleState,
    company_id: Uuid,
    decision_id: Uuid,
    idempotency_key: &str,
    principal_token: Option<&str>,
) -> (StatusCode, Value) {
    let mut request = Request::builder()
            .method(Method::POST)
            .uri(format!(
                "/api/company/companies/{company_id}/flywheel/selection-decisions/{decision_id}/prepare-claim"
            ))
            .header("content-type", "application/json");
    if let Some(token) = principal_token {
        request = request.header("x-hsm-principal-token", token);
    }
    let response = router()
        .with_state(state)
        .oneshot(
            request
                .body(Body::from(
                    json!({"idempotency_key":idempotency_key}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}

pub(super) async fn direct_claim_request(
    state: ConsoleState,
    company_id: Uuid,
    body: Value,
    principal_token: Option<&str>,
) -> (StatusCode, Value) {
    let mut request = Request::builder()
        .method(Method::POST)
        .uri(format!(
            "/api/company/companies/{company_id}/flywheel/claim-offers"
        ))
        .header("content-type", "application/json");
    if let Some(token) = principal_token {
        request = request.header("x-hsm-principal-token", token);
    }
    let response = router()
        .with_state(state)
        .oneshot(request.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}

#[test]
fn required_skill_parser_is_bounded_to_declared_skill_refs() {
    let skills = required_skills(&json!([
        {"kind":"skill","ref":"Rust"},
        {"kind":"tool","ref":"shell"},
        {"kind":"skill","ref":"rust"},
        {"kind":"skill","ref":""}
    ]));
    assert_eq!(skills, vec!["rust"]);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn selector_excludes_blocked_human_and_capability_mismatched_work(pool: PgPool) {
    let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('flywheel-selector','Flywheel Selector') RETURNING id",
        )
        .fetch_one(&pool).await.unwrap();
    sqlx::query("INSERT INTO company_agents(company_id,name,capabilities) VALUES($1,'rust-agent','rust,sql')")
            .bind(company_id).execute(&pool).await.unwrap();
    let ready: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,priority,display_number,capability_refs) \
         VALUES($1,'Ready','open',10,1,$2) RETURNING id",
    )
    .bind(company_id)
    .bind(SqlxJson(json!([
        {"ref":" Rust "},
        {"kind":"skill","ref":"python","role":"optional"},
        {"kind":"skill","ref":"go","role":" Advisory "},
        {"kind":"skill","ref":"ruby","role":"related"}
    ])))
    .fetch_one(&pool)
    .await
    .unwrap();
    let blocked: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,priority,display_number) VALUES($1,'Blocked','open',99,2) RETURNING id",
        ).bind(company_id).fetch_one(&pool).await.unwrap();
    let predecessor: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number,requires_human) VALUES($1,'Predecessor','open',3,true) RETURNING id",
        ).bind(company_id).fetch_one(&pool).await.unwrap();
    sqlx::query(
        "INSERT INTO task_dependencies(company_id,task_id,depends_on_task_id) VALUES($1,$2,$3)",
    )
    .bind(company_id)
    .bind(blocked)
    .bind(predecessor)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO tasks(company_id,title,state,priority,display_number,requires_human) VALUES($1,'Human','open',99,4,true)")
            .bind(company_id).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO tasks(company_id,title,state,priority,display_number,capability_refs) VALUES($1,'Python','open',99,5,'[{\"kind\":\"skill\",\"ref\":\"python\"}]')")
            .bind(company_id).execute(&pool).await.unwrap();

    let ranked = rank_ready_tasks(&pool, company_id, Some("rust-agent"), 20)
        .await
        .unwrap();
    assert_eq!(ranked.len(), 1, "optional skills must not hide ready work");
    assert_eq!(ranked[0].task_id, ready);
    assert_eq!(ranked[0].capability_fit, "exact");
    assert_eq!(ranked[0].required_skills, vec!["rust"]);
    assert!(ranked[0].advisory_only);
    assert!(
        rank_ready_tasks(&pool, company_id, Some("missing-agent"), 20)
            .await
            .unwrap()
            .is_empty()
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn selector_refuses_uuid_shaped_name_that_conflicts_with_an_agent_id(pool: PgPool) {
    let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('flywheel-uuid-name-conflict','Flywheel UUID Name Conflict') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
    let id_interpretation: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,status) VALUES($1,'id-target','active') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO company_agents(company_id,name,status) VALUES($1,$2,'active')")
        .bind(company_id)
        .bind(id_interpretation.to_string())
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Ready','open',1)",
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .unwrap();

    assert!(
        rank_ready_tasks(&pool, company_id, Some(&id_interpretation.to_string()), 20)
            .await
            .unwrap()
            .is_empty(),
        "ambiguous name/UUID identity must fail closed before selection"
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn selector_refuses_implicit_uuid_shaped_owner_that_conflicts_with_an_agent_id(pool: PgPool) {
    let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('flywheel-implicit-uuid-name-conflict','Flywheel Implicit UUID Name Conflict') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
    let id_interpretation: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,status) VALUES($1,'id-target','active') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO company_agents(company_id,name,status) VALUES($1,$2,'active')")
        .bind(company_id)
        .bind(id_interpretation.to_string())
        .execute(&pool)
        .await
        .unwrap();
    let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number,owner_persona) VALUES($1,'Ready','open',1,$2) RETURNING id",
        )
        .bind(company_id)
        .bind(id_interpretation.to_string())
        .fetch_one(&pool)
        .await
        .unwrap();

    let ranked = rank_ready_tasks(&pool, company_id, None, 20).await.unwrap();
    assert!(
        ranked.iter().all(|candidate| candidate.task_id != task_id),
        "ambiguous implicit owner identity must fail closed before selection"
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn selector_refuses_implicit_simple_uuid_owner_conflict(pool: PgPool) {
    let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('flywheel-implicit-simple-uuid-conflict','Flywheel Implicit Simple UUID Conflict') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
    let id_interpretation: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,status) VALUES($1,'id-target','active') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    let simple = id_interpretation.simple().to_string();
    let parsed: (
        Option<Uuid>,
        Option<Uuid>,
        Option<Uuid>,
        Option<Uuid>,
        Option<Uuid>,
        Option<Uuid>,
    ) = sqlx::query_as(
        r#"SELECT public.company_agent_ref_uuid($1),
                      public.company_agent_ref_uuid($2),
                      public.company_agent_ref_uuid($3),
                      public.company_agent_ref_uuid($4),
                      public.company_agent_ref_uuid($5),
                      public.company_agent_ref_uuid($6)"#,
    )
    .bind(id_interpretation.to_string())
    .bind(&simple)
    .bind(format!("{{{id_interpretation}}}"))
    .bind(format!("urn:uuid:{id_interpretation}"))
    .bind(format!("{{{simple}}}"))
    .bind(format!("URN:UUID:{id_interpretation}"))
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(parsed.0, Some(id_interpretation));
    assert_eq!(parsed.1, Some(id_interpretation));
    assert_eq!(parsed.2, Some(id_interpretation));
    assert_eq!(parsed.3, Some(id_interpretation));
    assert_eq!(parsed.4, None, "braced simple UUID is not accepted by Rust");
    assert_eq!(
        parsed.5, None,
        "uppercase URN prefix is not accepted by Rust"
    );
    sqlx::query("INSERT INTO company_agents(company_id,name,status) VALUES($1,$2,'active')")
        .bind(company_id)
        .bind(&simple)
        .execute(&pool)
        .await
        .unwrap();
    let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number,owner_persona) VALUES($1,'Ready','open',1,$2) RETURNING id",
        )
        .bind(company_id)
        .bind(&simple)
        .fetch_one(&pool)
        .await
        .unwrap();

    let ranked = rank_ready_tasks(&pool, company_id, None, 20).await.unwrap();
    assert!(ranked.iter().all(|candidate| candidate.task_id != task_id));
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn selector_evaluates_the_assigned_active_agents_capabilities_by_default(pool: PgPool) {
    let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('flywheel-owner-fit','Flywheel Owner Fit') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
    sqlx::query(
            "INSERT INTO company_agents(company_id,name,capabilities,adapter_config) VALUES($1,'rust-agent','rust','{\"paperclip\":{\"skills\":[\"sql\"]}}')",
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .unwrap();
    let exact: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number,owner_persona,capability_refs) VALUES($1,'Exact','open',1,'rust-agent','[{\"kind\":\"skill\",\"ref\":\"sql\"}]') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    let missing: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number,owner_persona,capability_refs) VALUES($1,'Missing','open',2,'rust-agent','[{\"kind\":\"skill\",\"ref\":\"python\"}]') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();

    let ranked = rank_ready_tasks(&pool, company_id, None, 20).await.unwrap();
    let exact = ranked.iter().find(|row| row.task_id == exact).unwrap();
    assert_eq!(exact.agent_ref.as_deref(), Some("rust-agent"));
    assert_eq!(exact.capability_fit, "exact");
    assert_eq!(exact.matched_skills, vec!["sql"]);
    let missing = ranked.iter().find(|row| row.task_id == missing).unwrap();
    assert_eq!(missing.agent_ref.as_deref(), Some("rust-agent"));
    assert_eq!(missing.capability_fit, "missing_required_skill");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn selector_enforces_configured_capacity_and_budget_without_soft_scoring(pool: PgPool) {
    let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('flywheel-constraints','Flywheel Constraints') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO company_autonomy_policies(company_id,max_concurrent_runs,daily_budget_usd) VALUES($1,2,10)")
            .bind(company_id).execute(&pool).await.unwrap();
    let agent_id: Uuid = sqlx::query_scalar("INSERT INTO company_agents(company_id,name,status,budget_monthly_cents) VALUES($1,'worker-a','active',1000) RETURNING id")
            .bind(company_id).fetch_one(&pool).await.unwrap();
    let ready: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number,owner_persona) VALUES($1,'Ready','open',1,'worker-a') RETURNING id",
        )
        .bind(company_id).fetch_one(&pool).await.unwrap();
    let active: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number,owner_persona) VALUES($1,'Active','in_progress',2,'worker-a') RETURNING id",
        )
        .bind(company_id).fetch_one(&pool).await.unwrap();
    sqlx::query("INSERT INTO agent_runs(company_id,task_id,status,external_system) VALUES($1,$2,'running','hsm')")
            .bind(company_id).bind(active).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO spend_events(company_id,company_agent_id,agent_ref,kind,amount) VALUES($1,$2,'worker-a','llm',0.50)")
            .bind(company_id).bind(agent_id).execute(&pool).await.unwrap();

    let available = rank_ready_tasks(&pool, company_id, Some("worker-a"), 20)
        .await
        .unwrap();
    assert_eq!(available.len(), 1);
    assert_eq!(available[0].task_id, ready);
    for component in available[0].score_components.iter().filter(|component| {
        matches!(
            component.name,
            "company_capacity" | "company_daily_budget_cents" | "agent_monthly_budget_cents"
        )
    }) {
        assert_eq!(component.contribution, 0, "constraint cannot buy rank");
        assert!(component.detail.contains("status=available"));
    }

    sqlx::query("UPDATE company_autonomy_policies SET max_concurrent_runs=1 WHERE company_id=$1")
        .bind(company_id)
        .execute(&pool)
        .await
        .unwrap();
    assert!(rank_ready_tasks(&pool, company_id, Some("worker-a"), 20)
        .await
        .unwrap()
        .is_empty());

    sqlx::query("UPDATE company_autonomy_policies SET max_concurrent_runs=2,daily_budget_usd=0.25 WHERE company_id=$1")
            .bind(company_id).execute(&pool).await.unwrap();
    assert!(rank_ready_tasks(&pool, company_id, Some("worker-a"), 20)
        .await
        .unwrap()
        .is_empty());

    sqlx::query("UPDATE company_autonomy_policies SET daily_budget_usd=10 WHERE company_id=$1")
        .bind(company_id)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "UPDATE company_agents SET budget_monthly_cents=25 WHERE company_id=$1 AND name='worker-a'",
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .unwrap();
    assert!(rank_ready_tasks(&pool, company_id, Some("worker-a"), 20)
        .await
        .unwrap()
        .is_empty());

    sqlx::query("UPDATE company_agents SET budget_monthly_cents=1000 WHERE company_id=$1 AND name='worker-a'")
            .bind(company_id).execute(&pool).await.unwrap();
    sqlx::query(
            "INSERT INTO spend_events(company_id,agent_ref,kind,amount) VALUES($1,'retired-or-reused-worker','llm',0.01)",
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .unwrap();
    assert!(
        rank_ready_tasks(&pool, company_id, Some("worker-a"), 20)
            .await
            .unwrap()
            .is_empty(),
        "unresolved current-month agent spend must fail closed before ranking"
    );
    sqlx::query("DELETE FROM spend_events WHERE company_id=$1 AND company_agent_id IS NULL")
        .bind(company_id)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE company_autonomy_policies SET kill_switch=true WHERE company_id=$1")
        .bind(company_id)
        .execute(&pool)
        .await
        .unwrap();
    assert!(rank_ready_tasks(&pool, company_id, Some("worker-a"), 20)
        .await
        .unwrap()
        .is_empty());
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn bead_evidence_is_executor_attested_bounded_current_and_append_only(pool: PgPool) {
    use crate::company_os::bead_correlation::link_bead_to_task;

    let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('flywheel-bead-evidence','Flywheel Bead Evidence') RETURNING id",
        )
        .fetch_one(&pool).await.unwrap();
    let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Ready','open',1) RETURNING id",
        )
        .bind(company_id).fetch_one(&pool).await.unwrap();
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-flywheel-bead-evidence"),
        Some(pool.clone()),
    );
    let now = Utc::now();
    let body = json!({
        "bead_id":"hsm-selector-evidence",
        "task_id":task_id,
        "canonical_status":"in_progress",
        "captured_at":now,
        "expires_at":now + chrono::Duration::hours(1),
        "gate_summary":{"all_required_passed":true,"bv_drift":"pass","critical":0,"warning":1},
        "capacity_summary":{"agents":2,"estimated_days":1.5},
        "source_revision":format!("beads-snapshot-sha256:{};epoch-sha256:{}", "a".repeat(64), "b".repeat(64))
    });
    let (unauthorized, _) =
        bead_evidence_request(state.clone(), company_id, body.clone(), false).await;
    assert_eq!(unauthorized, StatusCode::UNAUTHORIZED);
    let (unlinked, _) = bead_evidence_request(state.clone(), company_id, body.clone(), true).await;
    assert_eq!(unlinked, StatusCode::CONFLICT);

    link_bead_to_task(
        &pool,
        company_id,
        "hsm-selector-evidence",
        task_id,
        "test",
        "owner",
    )
    .await
    .unwrap();
    let (created, first) =
        bead_evidence_request(state.clone(), company_id, body.clone(), true).await;
    assert_eq!(created, StatusCode::CREATED, "{first}");
    assert_eq!(first["created"], true);
    assert_eq!(first["evidence"]["canonical_status"], "in_progress");
    let evidence_id: Uuid = serde_json::from_value(first["evidence"]["id"].clone()).unwrap();
    let digest = first["evidence"]["snapshot_digest"].as_str().unwrap();
    assert_eq!(digest.len(), 64);

    let (replayed, second) = bead_evidence_request(state, company_id, body, true).await;
    assert_eq!(replayed, StatusCode::OK);
    assert_eq!(second["created"], false);
    assert_eq!(second["evidence"]["id"], first["evidence"]["id"]);
    let receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='authored_flywheel_bead_evidence_recorded'",
        ).bind(company_id).fetch_one(&pool).await.unwrap();
    assert_eq!(receipts, 1);

    let ranked = rank_ready_tasks(&pool, company_id, None, 20).await.unwrap();
    assert_eq!(ranked.len(), 1);
    assert_eq!(ranked[0].bead_evidence.status, "current");
    assert_eq!(
        ranked[0].bead_evidence.snapshot_digest.as_deref(),
        Some(digest)
    );
    assert_eq!(
        ranked[0].bead_evidence.gate_summary.as_ref().unwrap()["bv_drift"],
        "pass"
    );

    assert!(sqlx::query(
        "UPDATE company_flywheel_bead_evidence SET source_revision='forged' WHERE id=$1"
    )
    .bind(evidence_id)
    .execute(&pool)
    .await
    .is_err());
    assert!(
        sqlx::query("DELETE FROM company_flywheel_bead_evidence WHERE id=$1")
            .bind(evidence_id)
            .execute(&pool)
            .await
            .is_err()
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn projection_reconciliation_health_preserves_failure_and_recovery(pool: PgPool) {
    let company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('projection-health','Projection Health') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-projection-health"),
        Some(pool.clone()),
    );
    // Quiet with nobody able to sign in is a person's problem, not a wait.
    assert_eq!(
        projection_health_request(state.clone(), company_id).await["status"],
        "enrollment_required"
    );
    sqlx::query(
        r#"WITH worker AS (
               INSERT INTO company_agents(company_id,name,role,adapter_type,status)
               VALUES($1,'beads-outbox-worker-health','worker','beads-outbox-worker','active')
               RETURNING id,name
           )
           INSERT INTO company_principal_tokens(
               company_id,principal,token_hash,created_by,principal_kind,principal_id,expires_at)
           SELECT $1,name,$2,'test','company_agent',id,now()+interval '1 day' FROM worker"#,
    )
    .bind(company_id)
    .bind("e".repeat(64))
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(
        projection_health_request(state.clone(), company_id).await["status"],
        "never_run"
    );
    let failed_reconciliation = Uuid::new_v4();
    let (started, _) = projection_event_request(
        state.clone(),
        company_id,
        json!({
            "reconciliation_id":failed_reconciliation,
            "event_type":"started",
            "summary":{"trigger":"test"},
        }),
    )
    .await;
    assert_eq!(started, StatusCode::CREATED);
    assert_eq!(
        projection_health_request(state.clone(), company_id).await["status"],
        "running"
    );

    let (failed, _) = projection_event_request(
        state.clone(),
        company_id,
        json!({
            "reconciliation_id":failed_reconciliation,
            "event_type":"failed",
            "summary":{"retryable":true},
            "error_class":"SnapshotUnavailable",
        }),
    )
    .await;
    assert_eq!(failed, StatusCode::CREATED);
    let failed_health = projection_health_request(state.clone(), company_id).await;
    assert_eq!(failed_health["status"], "failed");
    assert_eq!(failed_health["consecutive_failures"], 1);
    assert_eq!(failed_health["failure_alarm"], false);
    assert!(failed_health["failing_since"].is_string());

    let mut threshold_response = Value::Null;
    for _ in 0..4 {
        let (status, response) = projection_event_request(
            state.clone(),
            company_id,
            json!({
                "reconciliation_id":Uuid::new_v4(),
                "event_type":"failed",
                "summary":{"retryable":true},
                "error_class":"SnapshotUnavailable",
            }),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        threshold_response = response;
    }
    let emitted = &threshold_response["escalation"];
    assert_eq!(emitted["schema"], "hsm.company_os.escalation.v1");
    assert_eq!(emitted["scope"], "company");
    assert_eq!(emitted["scope_id"], company_id.to_string());
    assert_eq!(emitted["streak"], 5);
    assert_eq!(emitted["threshold"], 5);
    assert_eq!(emitted["requested_authority"], "advise");
    assert!(emitted["evidence"]
        .as_str()
        .is_some_and(|pointer| pointer.starts_with("projection_reconciliation_event:")));
    let persisted: SqlxJson<Value> = sqlx::query_scalar(
        r#"SELECT payload FROM governance_events
           WHERE company_id=$1 AND action='beads_projection_escalation'
           ORDER BY created_at DESC,id DESC LIMIT 1"#,
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(persisted.0, *emitted);
    let streak_health = projection_health_request(state.clone(), company_id).await;
    assert_eq!(streak_health["consecutive_failures"], 5);
    assert_eq!(
        streak_health["failure_alarm"], true,
        "five consecutive failures must raise the alarm"
    );

    let (drift_refused, _) = projection_event_request(
        state.clone(),
        company_id,
        json!({
            "reconciliation_id":Uuid::new_v4(),
            "event_type":"succeeded",
            "source_revision":format!("beads-snapshot-sha256:{};epoch-sha256:{}", "a".repeat(64), "b".repeat(64)),
            "summary":{"canonicalBeads":2,"linkedProjections":1,"unresolvedProjectionDrift":1},
        }),
    )
    .await;
    assert_eq!(drift_refused, StatusCode::BAD_REQUEST);

    sqlx::query(
        r#"INSERT INTO company_beads_projection_reconciliation_events
           (company_id,reconciliation_id,event_type,source_revision,summary)
           VALUES($1,$2,'succeeded',$3,$4)"#,
    )
    .bind(company_id)
    .bind(Uuid::new_v4())
    .bind(format!(
        "beads-snapshot-sha256:{};epoch-sha256:{}",
        "c".repeat(64),
        "d".repeat(64)
    ))
    .bind(SqlxJson(json!({"unresolvedProjectionDrift":2})))
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(
        projection_health_request(state.clone(), company_id).await["status"],
        "drifted"
    );

    let recovered_reconciliation = Uuid::new_v4();
    for body in [
        json!({
            "reconciliation_id":recovered_reconciliation,
            "event_type":"started",
            "summary":{"trigger":"retry"},
        }),
        json!({
            "reconciliation_id":recovered_reconciliation,
            "event_type":"succeeded",
            "source_revision":format!("beads-snapshot-sha256:{};epoch-sha256:{}", "e".repeat(64), "f".repeat(64)),
            "summary":{"canonicalBeads":2,"linkedProjections":3,"unresolvedProjectionDrift":0},
        }),
    ] {
        let (status, _) = projection_event_request(state.clone(), company_id, body).await;
        assert_eq!(status, StatusCode::CREATED);
    }
    let health = projection_health_request(state, company_id).await;
    assert_eq!(health["status"], "healthy");
    assert_eq!(
        health["last_success"]["summary"]["unresolvedProjectionDrift"],
        0
    );
    assert_eq!(
        health["consecutive_failures"], 0,
        "recovery resets the failure streak"
    );
    assert_eq!(health["failure_alarm"], false);
    assert!(health["failing_since"].is_null());

    let foreign_company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('projection-health-foreign','Projection Health Foreign') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO company_beads_projection_reconciliation_events
           (company_id,reconciliation_id,event_type,source_revision,summary,error_class)
           VALUES($1,$2,'failed',NULL,'{}'::jsonb,'ForeignFailure')"#,
    )
    .bind(foreign_company_id)
    .bind(Uuid::new_v4())
    .execute(&pool)
    .await
    .unwrap();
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
    let runtime_health = projection_health_request(
        ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-projection-health-runtime-role"),
            Some(runtime_pool),
        ),
        company_id,
    )
    .await;
    assert_eq!(runtime_health["status"], "healthy");
    assert_eq!(
        runtime_health["latest_event"]["company_id"],
        company_id.to_string()
    );
    assert_ne!(
        runtime_health["latest_event"]["company_id"],
        foreign_company_id.to_string()
    );

    assert!(sqlx::query(
        "UPDATE company_beads_projection_reconciliation_events SET error_class='forged' WHERE company_id=$1"
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .is_err());
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn selection_decision_is_atomic_idempotent_and_append_only(pool: PgPool) {
    let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('flywheel-decision','Flywheel Decision') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
    let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Ready','open',1) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-flywheel-decision"),
        Some(pool.clone()),
    );
    let body = json!({"task_id":task_id,"idempotency_key":"selection-1"});
    let (status, first) = selection_request(state.clone(), company_id, body.clone()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(first["replayed"], false);
    assert_eq!(first["recommendation"]["task_id"], json!(task_id));
    assert_eq!(
        first["recommendation"]["advisory_context"]["authoritative_for_admission"],
        false
    );
    assert_eq!(
        first["recommendation"]["advisory_context"]["promotion_gate"],
        "required_before_model_signal_use"
    );
    assert_eq!(
        first["recommendation"]["advisory_context_digest"]
            .as_str()
            .map(str::len),
        Some(64)
    );
    let decision_id: Uuid = serde_json::from_value(first["decision_id"].clone()).unwrap();
    let receipt_id: Uuid = serde_json::from_value(first["receipt_id"].clone()).unwrap();

    let (status, replay) = selection_request(state.clone(), company_id, body).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(replay["replayed"], true);
    assert_eq!(replay["decision_id"], first["decision_id"]);
    assert_eq!(replay["receipt_id"], first["receipt_id"]);

    let (status, conflict) = selection_request(
        state,
        company_id,
        json!({"task_id":task_id,"idempotency_key":"selection-1","actor":"another-operator"}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        conflict["error"],
        "actor does not match authenticated principal"
    );
    let decision_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_flywheel_selection_decisions WHERE company_id=$1",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let receipt_count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='authored_flywheel_selection_recorded'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(decision_count, 1);
    assert_eq!(receipt_count, 1);
    let update = sqlx::query("UPDATE company_flywheel_selection_decisions SET score=0 WHERE id=$1")
        .bind(decision_id)
        .execute(&pool)
        .await;
    assert!(update.is_err(), "decision rows must be append-only");
    let delete = sqlx::query("DELETE FROM company_flywheel_selection_decisions WHERE id=$1")
        .bind(decision_id)
        .execute(&pool)
        .await;
    assert!(delete.is_err(), "decision rows must be append-only");
    let linked_receipt: Uuid = sqlx::query_scalar(
        "SELECT receipt_id FROM company_flywheel_selection_decisions WHERE id=$1",
    )
    .bind(decision_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(linked_receipt, receipt_id);

    let exploration: SqlxJson<Value> = sqlx::query_scalar(
        r#"SELECT jsonb_build_object(
                   'id',id,
                   'policy_snapshot',policy_snapshot,
                   'policy_hash',policy_hash,
                   'context_digest',context_digest,
                   'assignment_mode',assignment_mode,
                   'fallback_reason',fallback_reason,
                   'rng_algorithm',rng_algorithm,
                   'rng_seed',rng_seed,
                   'rng_draw',rng_draw,
                   'operator_response',operator_response,
                   'eligible_candidate_count',eligible_candidate_count,
                   'returned_candidate_count',returned_candidate_count,
                   'truncated',truncated,
                   'truncation_rule',truncation_rule,
                   'advisory_only',advisory_only,
                   'changes_selector_score',changes_selector_score,
                   'changes_admission',changes_admission)
               FROM company_flywheel_exploration_decisions
              WHERE company_id=$1 AND selection_decision_id=$2"#,
    )
    .bind(company_id)
    .bind(decision_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(exploration["assignment_mode"], "deterministic_shadow");
    assert_eq!(exploration["fallback_reason"], "exploration_disabled");
    assert_eq!(
        exploration["operator_response"],
        "not_requested_shadow_only"
    );
    assert_eq!(exploration["eligible_candidate_count"], 1);
    assert_eq!(exploration["returned_candidate_count"], 1);
    assert_eq!(exploration["truncated"], false);
    assert_eq!(
        exploration["truncation_rule"]["kind"],
        "complete_eligible_slate"
    );
    assert_eq!(exploration["advisory_only"], true);
    assert_eq!(exploration["changes_selector_score"], false);
    assert_eq!(exploration["changes_admission"], false);
    assert!(exploration["rng_algorithm"].is_null());
    assert!(exploration["rng_seed"].is_null());
    assert!(exploration["rng_draw"].is_null());
    assert_eq!(
        exploration["context_digest"],
        first["recommendation"]["advisory_context_digest"]
    );
    assert_eq!(
        exploration::policy_hash(&exploration["policy_snapshot"]),
        exploration["policy_hash"].as_str().unwrap()
    );
    let exploration_id: Uuid = serde_json::from_value(exploration["id"].clone()).unwrap();
    let propensity: SqlxJson<Value> = sqlx::query_scalar(
        r#"SELECT jsonb_build_object(
                   'task_id',task_id,
                   'rank',rank,
                   'selected',selected,
                   'propensity',propensity::text,
                   'feature_digest',feature_digest,
                   'feature_payload',feature_payload)
               FROM company_flywheel_exploration_propensities
              WHERE company_id=$1 AND exploration_decision_id=$2"#,
    )
    .bind(company_id)
    .bind(exploration_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(propensity["task_id"], json!(task_id));
    assert_eq!(propensity["rank"], 1);
    assert_eq!(propensity["selected"], true);
    assert_eq!(propensity["propensity"], "1.000000000000000000");
    assert_eq!(
        propensity["feature_digest"].as_str().map(str::len),
        Some(64)
    );
    assert_eq!(
        propensity["feature_payload"]["schema"],
        exploration::FEATURE_SCHEMA_VERSION
    );
    assert!(propensity["feature_payload"]["omissions"]
        .as_array()
        .is_some_and(|values| values.len() == 4));
    assert!(sqlx::query(
            "UPDATE company_flywheel_exploration_decisions SET operator_response='approved' WHERE id=$1"
        )
        .bind(exploration_id)
        .execute(&pool)
        .await
        .is_err());
    assert!(sqlx::query(
        "DELETE FROM company_flywheel_exploration_propensities WHERE exploration_decision_id=$1"
    )
    .bind(exploration_id)
    .execute(&pool)
    .await
    .is_err());
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn selection_evidence_records_exact_total_and_explicit_top_k_truncation(pool: PgPool) {
    let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('flywheel-truncation','Flywheel Truncation') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
    for display_number in 1..=55 {
        sqlx::query(
                "INSERT INTO tasks(company_id,title,state,priority,display_number) VALUES($1,$2,'open',$3,$4)",
            )
            .bind(company_id)
            .bind(format!("Candidate {display_number:02}"))
            .bind(100 - display_number)
            .bind(display_number)
            .execute(&pool)
            .await
            .unwrap();
    }
    let ranked = rank_ready_tasks_with_total(&pool, company_id, None, 50)
        .await
        .unwrap();
    assert_eq!(ranked.eligible_candidate_count, 55);
    assert_eq!(ranked.recommendations.len(), 50);
    let selected_task_id = ranked.recommendations[0].task_id;
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-flywheel-truncation"),
        Some(pool.clone()),
    );
    let (status, response) = selection_request(
        state,
        company_id,
        json!({"task_id":selected_task_id,"idempotency_key":"selection-truncated"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{response}");
    let decision_id: Uuid = serde_json::from_value(response["decision_id"].clone()).unwrap();
    let evidence: SqlxJson<Value> = sqlx::query_scalar(
            r#"SELECT jsonb_build_object(
                   'eligible',decision.eligible_candidate_count,
                   'returned',decision.returned_candidate_count,
                   'truncated',decision.truncated,
                   'rule',decision.truncation_rule,
                   'candidate_count',(
                       SELECT count(*) FROM company_flywheel_exploration_propensities propensity
                        WHERE propensity.company_id=decision.company_id
                          AND propensity.exploration_decision_id=decision.id),
                   'propensity_sum',(
                       SELECT sum(propensity)::text FROM company_flywheel_exploration_propensities propensity
                        WHERE propensity.company_id=decision.company_id
                          AND propensity.exploration_decision_id=decision.id))
               FROM company_flywheel_exploration_decisions decision
              WHERE decision.company_id=$1 AND decision.selection_decision_id=$2"#,
        )
        .bind(company_id)
        .bind(decision_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(evidence["eligible"], 55);
    assert_eq!(evidence["returned"], 50);
    assert_eq!(evidence["truncated"], true);
    assert_eq!(evidence["candidate_count"], 50);
    assert_eq!(evidence["propensity_sum"], "1.000000000000000000");
    assert_eq!(evidence["rule"]["kind"], "top_k_score_desc_task_id_asc");
    assert_eq!(evidence["rule"]["limit"], 50);
    assert_eq!(evidence["rule"]["eligible_total"], 55);
    assert_eq!(evidence["rule"]["omitted_count"], 5);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn exploration_learner_is_read_only_and_rls_tenant_scoped(pool: PgPool) {
    let mut companies = Vec::new();
    for (slug, display_number) in [("learner-one", 1_i64), ("learner-two", 2_i64)] {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id",
        )
        .bind(slug)
        .fetch_one(&pool)
        .await
        .unwrap();
        let task_id: Uuid = sqlx::query_scalar(
                "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,$2,'open',$3) RETURNING id",
            )
            .bind(company_id)
            .bind(format!("Task {display_number}"))
            .bind(display_number)
            .fetch_one(&pool)
            .await
            .unwrap();
        let state = ConsoleState::new(
            std::path::PathBuf::from(format!("/tmp/hsm-flywheel-{slug}")),
            Some(pool.clone()),
        );
        let (status, body) = selection_request(
            state,
            company_id,
            json!({"task_id":task_id,"idempotency_key":format!("{slug}-selection")}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        companies.push(company_id);
    }

    let mut learner = pool.begin().await.unwrap();
    sqlx::query("SET LOCAL ROLE hsm_company_readonly")
        .execute(&mut *learner)
        .await
        .unwrap();
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(companies[0])
        .execute(&mut *learner)
        .await
        .unwrap();
    let visible_companies: Vec<Uuid> = sqlx::query_scalar(
            "SELECT DISTINCT company_id FROM company_flywheel_exploration_decisions ORDER BY company_id",
        )
        .fetch_all(&mut *learner)
        .await
        .unwrap();
    assert_eq!(visible_companies, vec![companies[0]]);
    let privileges: (bool, bool, bool, bool) = sqlx::query_as(
            r#"SELECT has_table_privilege(current_user,'company_flywheel_exploration_decisions','SELECT'),
                      has_table_privilege(current_user,'company_flywheel_exploration_decisions','INSERT'),
                      has_table_privilege(current_user,'company_flywheel_exploration_decisions','UPDATE'),
                      has_table_privilege(current_user,'company_flywheel_exploration_decisions','DELETE')"#,
        )
        .fetch_one(&mut *learner)
        .await
        .unwrap();
    assert_eq!(privileges, (true, false, false, false));
    let mutation = sqlx::query(
            "UPDATE company_flywheel_exploration_decisions SET operator_response='approved' WHERE company_id=$1",
        )
        .bind(companies[0])
        .execute(&mut *learner)
        .await;
    assert!(
        mutation.is_err(),
        "the learner role must not mutate evidence"
    );
    learner.rollback().await.unwrap();
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn selection_decision_rejects_cross_tenant_task_without_evidence(pool: PgPool) {
    let source_company: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('flywheel-source','Flywheel Source') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
    let foreign_company: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('flywheel-foreign','Flywheel Foreign') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
    let foreign_task: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Foreign','open',1) RETURNING id",
        )
        .bind(foreign_company)
        .fetch_one(&pool)
        .await
        .unwrap();
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-flywheel-cross-tenant"),
        Some(pool.clone()),
    );
    let (status, body) = selection_request(
        state,
        source_company,
        json!({"task_id":foreign_task,"idempotency_key":"foreign-selection"}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["error"], "task is not currently recommendable");
    let decisions: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_flywheel_selection_decisions WHERE company_id=$1",
    )
    .bind(source_company)
    .fetch_one(&pool)
    .await
    .unwrap();
    let receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='authored_flywheel_selection_recorded'",
        )
        .bind(source_company)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(decisions, 0);
    assert_eq!(receipts, 0);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn selection_decision_receipt_failure_rolls_back_the_decision(pool: PgPool) {
    let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('flywheel-atomic','Flywheel Atomic') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
    let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Ready','open',1) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    sqlx::raw_sql(
        r#"CREATE FUNCTION fail_flywheel_selection_receipt() RETURNS trigger AS $$
               BEGIN
                   IF NEW.action = 'authored_flywheel_selection_recorded' THEN
                       RAISE EXCEPTION 'forced flywheel receipt failure';
                   END IF;
                   RETURN NEW;
               END;
               $$ LANGUAGE plpgsql;
               CREATE TRIGGER fail_flywheel_selection_receipt
               BEFORE INSERT ON governance_events_stored
               FOR EACH ROW EXECUTE FUNCTION fail_flywheel_selection_receipt();"#,
    )
    .execute(&pool)
    .await
    .unwrap();
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-flywheel-atomic"),
        Some(pool.clone()),
    );
    let (status, _) = selection_request(
        state,
        company_id,
        json!({"task_id":task_id,"idempotency_key":"receipt-failure"}),
    )
    .await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    let decisions: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_flywheel_selection_decisions WHERE company_id=$1",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='authored_flywheel_selection_recorded'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(decisions, 0);
    assert_eq!(receipts, 0);
}
