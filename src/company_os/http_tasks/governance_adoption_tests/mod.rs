//! Governance-adoption regressions for task HTTP handlers.
//!
//! Keeping this large live-PostgreSQL suite out of `http_tasks.rs` leaves the
//! production task surface readable while preserving private helper access.

use super::*;
use axum::body::{to_bytes, Body};
use axum::http::{Method, Request};
use chrono::DateTime;
use tower::ServiceExt;

mod agent_own_task_state_tests;
mod assignment_authority_tests;
mod authenticated_reopen_test;
mod close_pending_state_regression_tests;
mod conversation_delete_tests;
mod evidence_class_tests;
mod verification_tests;

async fn test_company_and_task(pool: &PgPool, slug: &str) -> (Uuid, Uuid) {
    let company_id = sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO companies (slug, display_name) VALUES ($1, $1) RETURNING id",
    )
    .bind(slug)
    .fetch_one(pool)
    .await
    .unwrap();
    let task_id = sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO tasks (company_id, title, display_number) VALUES ($1, 'test task', 1) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .unwrap();
    (company_id, task_id)
}

async fn seed_active_test_agent(pool: &PgPool, company_id: Uuid, name: &str) {
    sqlx::query(
        "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,$2,'worker','active')",
    )
    .bind(company_id)
    .bind(name)
    .execute(pool)
    .await
    .unwrap();
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn list_tasks_honors_state_agent_and_limit_query_filters(pool: PgPool) {
    let company_id = sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO companies (slug, display_name) VALUES ('task-list-filters', 'task-list-filters') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    for (title, task_state, owner, checkout, priority, display_number) in [
        ("done-owner", "done", Some("worker-a"), None, 9, 1),
        ("done-checkout", "done", None, Some("worker-a"), 8, 2),
        ("done-other", "done", Some("worker-b"), None, 10, 3),
        ("open-owner", "open", Some("worker-a"), None, 20, 4),
    ] {
        sqlx::query(
            r#"INSERT INTO tasks
               (company_id,title,state,owner_persona,checked_out_by,priority,display_number)
               VALUES ($1,$2,$3,$4,$5,$6,$7)"#,
        )
        .bind(company_id)
        .bind(title)
        .bind(task_state)
        .bind(owner)
        .bind(checkout)
        .bind(priority)
        .bind(display_number)
        .execute(&pool)
        .await
        .unwrap();
    }
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-task-list-filters"),
        Some(pool),
    );
    let list = |query: &'static str| {
        let state = state.clone();
        async move {
            let response = router()
                .with_state(state)
                .oneshot(
                    Request::builder()
                        .uri(format!("/api/company/companies/{company_id}/tasks?{query}"))
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            let status = response.status();
            let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
            let body: Value = serde_json::from_slice(&bytes).unwrap();
            (status, body)
        }
    };

    let (status, body) = list("state=done&agent=worker-a&limit=10").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|task| task["title"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["done-owner", "done-checkout"]
    );

    let (_, body) = list("state=done&agent=worker-a&limit=1").await;
    assert_eq!(
        body["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|task| task["title"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["done-owner"]
    );

    let (_, body) = list("state=done&agent=worker-a&limit=1&offset=1").await;
    assert_eq!(
        body["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|task| task["title"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["done-checkout"]
    );

    let (_, body) = list("state=open&agent=worker-a&limit=10").await;
    assert_eq!(
        body["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|task| task["title"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["open-owner"]
    );

    let (_, body) = list("state=done&agent=worker-b&limit=10").await;
    assert_eq!(
        body["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|task| task["title"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["done-other"]
    );

    let (status, body) = list("state=not-a-task-state").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"], "unknown task state filter");

    for query in ["limit=0", "limit=501", "offset=-1", "offset=100001"] {
        let (status, _) = list(query).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "query={query}");
    }
    assert_eq!(
        normalize_list_tasks_query(ListTasksQuery {
            agent: Some("x".repeat(257)),
            ..Default::default()
        })
        .unwrap_err()
        .0,
        StatusCode::BAD_REQUEST
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn checkout_release_never_promotes_a_dispatch_bound_snapshot(pool: PgPool) {
    let (company_id, task_id) = test_company_and_task(&pool, "release-bound-snapshot").await;
    let run_id: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,task_id,status) VALUES($1,$2,'running') RETURNING id",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO task_run_snapshots(
               task_id,company_id,run_id,dispatch_generation,run_status
           ) VALUES($1,$2,$3,$4,'running')"#,
    )
    .bind(task_id)
    .bind(company_id)
    .bind(run_id)
    .bind(Uuid::new_v4())
    .execute(&pool)
    .await
    .unwrap();

    let mut tx = pool.begin().await.unwrap();
    finalize_run_snapshot_on_release(&mut tx, task_id)
        .await
        .unwrap();
    tx.commit().await.unwrap();

    let snapshot: (String, Option<DateTime<Utc>>) =
        sqlx::query_as("SELECT run_status,finished_at FROM task_run_snapshots WHERE task_id=$1")
            .bind(task_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(snapshot, ("running".into(), None));
}

async fn owner_headers(pool: &PgPool, company_id: Uuid, name: &str) -> HeaderMap {
    principal_headers(pool, company_id, name, "owner").await
}

async fn principal_headers(pool: &PgPool, company_id: Uuid, name: &str, role: &str) -> HeaderMap {
    let owner_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role) VALUES($1,$2,$3) RETURNING id",
    )
    .bind(company_id)
    .bind(name)
    .bind(role)
    .fetch_one(pool)
    .await
    .unwrap();
    let token = format!("hsm-task-owner-{name}-{}", Uuid::new_v4());
    sqlx::query(
        "INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,$2,$3,'test','company_agent',$4)",
    )
    .bind(company_id)
    .bind(name)
    .bind(super::super::work_package_governance::hash_principal_token(&token))
    .bind(owner_id)
    .execute(pool)
    .await
    .unwrap();
    // tbh.1 fail-closed default: a live token is no longer authority on its
    // own — the principal needs a scoped delegation from an owner/admin.
    delegate_task_scope(pool, company_id, name, owner_id).await;
    let mut headers = HeaderMap::new();
    headers.insert(
        super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
        token.parse().unwrap(),
    );
    headers
}

/// Grant `company_os:tasks` to a company_agent grantee. The grantor is a
/// dedicated owner agent because the delegation lookup requires the
/// grantor to be an ACTIVE company_agent whose role is owner or admin.
async fn delegate_task_scope(pool: &PgPool, company_id: Uuid, grantee: &str, grantee_id: Uuid) {
    let grantor_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'delegation-root','owner','active') ON CONFLICT(company_id,name) DO UPDATE SET status='active', role='owner' RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO company_delegations
           (company_id,grantor,grantee,action_scope,expires_at,
            grantor_kind,grantor_id,grantee_kind,grantee_id)
           VALUES ($1,'delegation-root',$2,$3,now()+interval '1 hour',
                   'company_agent',$4,'company_agent',$5)
           ON CONFLICT DO NOTHING"#,
    )
    .bind(company_id)
    .bind(grantee)
    .bind(super::super::work_package_governance::SCOPE_TASKS)
    .bind(grantor_id)
    .bind(grantee_id)
    .execute(pool)
    .await
    .unwrap();
}

async fn human_owner_authority(
    pool: &PgPool,
    company_id: Uuid,
    display_alias: &str,
) -> (HeaderMap, String, Uuid) {
    let authority = crate::company_os::tool_call_approvals::seed_test_human_decision_authority(
        pool,
        company_id,
        display_alias,
        "owner",
    )
    .await;
    let principal = format!("human-membership:{}", authority.membership_id);
    let mut headers = HeaderMap::new();
    headers.insert(
        super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
        authority.principal_token.parse().unwrap(),
    );
    (headers, principal, authority.membership_id)
}

/// Grant the deliberately separate work-assignment authority. Tests use this
/// to prove that `company_os:tasks` alone cannot direct work to another agent.
async fn human_owner_headers(pool: &PgPool, company_id: Uuid, actor: &str) -> HeaderMap {
    human_owner_authority(pool, company_id, actor).await.0
}

async fn delegate_assignment_scope(
    pool: &PgPool,
    company_id: Uuid,
    grantee: &str,
    grantee_id: Uuid,
) {
    let grantor_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'delegation-root','owner','active') ON CONFLICT(company_id,name) DO UPDATE SET status='active', role='owner' RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO company_delegations
           (company_id,grantor,grantee,action_scope,expires_at,
            grantor_kind,grantor_id,grantee_kind,grantee_id)
           VALUES ($1,'delegation-root',$2,$3,now()+interval '1 hour',
                   'company_agent',$4,'company_agent',$5)
           ON CONFLICT DO NOTHING"#,
    )
    .bind(company_id)
    .bind(grantee)
    .bind(super::super::work_package_governance::SCOPE_ASSIGNMENTS)
    .bind(grantor_id)
    .bind(grantee_id)
    .execute(pool)
    .await
    .unwrap();
}

/// Seed a fully governed company_agent principal (agent + token +
/// `company_os:tasks` delegation) and return its header map. Used by tests
/// that previously called handlers with a bare `HeaderMap::new()`, which
/// stopped being mutation authority under tbh.1's fail-closed default.
async fn governed_task_headers(pool: &PgPool, company_id: Uuid, name: &str) -> HeaderMap {
    let agent_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,$2,'worker','active') ON CONFLICT(company_id,name) DO UPDATE SET status='active' RETURNING id",
    )
    .bind(company_id)
    .bind(name)
    .fetch_one(pool)
    .await
    .unwrap();
    let token = format!("hsmp_tasks_{}_{}", name, Uuid::new_v4().simple());
    sqlx::query(
        "INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,$2,$3,'test','company_agent',$4)",
    )
    .bind(company_id)
    .bind(name)
    .bind(super::super::work_package_governance::hash_principal_token(&token))
    .bind(agent_id)
    .execute(pool)
    .await
    .unwrap();
    delegate_task_scope(pool, company_id, name, agent_id).await;
    let mut headers = HeaderMap::new();
    headers.insert(
        super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
        token.parse().unwrap(),
    );
    headers
}

fn promoted_overlay(
    source_run_id: Uuid,
    proposed_by: &str,
    verified_by: Option<&str>,
    promote: bool,
) -> PostHarnessOverlayBody {
    let mut meta = json!({
        "artifact_kind": "harness_overlay",
        "schema_version": "1",
        "source_run_id": source_run_id,
        "proposed_by": proposed_by,
        "promote": promote,
    });
    if let Some(verified_by) = verified_by {
        meta["verified_by"] = json!(verified_by);
    }
    PostHarnessOverlayBody {
        apply: Some(ApplyHarnessOverlayBody {
            text: "promoted instruction".to_string(),
            overlay_id: Some("auth-test".to_string()),
            meta: Some(meta),
        }),
        clear: false,
        overlay_id: None,
    }
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn promoted_overlay_requires_the_authenticated_distinct_verifier(pool: PgPool) {
    let (company_id, task_id) =
        test_company_and_task(&pool, "promoted-overlay-verifier-auth").await;
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-promoted-overlay-verifier-auth"),
        Some(pool.clone()),
    );
    let headers = principal_headers(&pool, company_id, "candidate-a", "worker").await;
    let (candidate_human_headers, candidate_principal, candidate_membership_id) =
        human_owner_authority(&pool, company_id, "candidate-a").await;
    let (reviewer_headers, reviewer_principal, _) =
        human_owner_authority(&pool, company_id, "reviewer-b").await;
    let source_run_id = Uuid::new_v4();
    let mut fake_meta = json!({
        "artifact_kind":"harness_overlay",
        "schema_version":"1",
        "source_run_id":source_run_id,
        "overlay_id":"forged-note",
        "proposed_by":"other-agent",
    });
    let fake_digest = overlay_proposal_digest("promoted instruction", &fake_meta);
    fake_meta["proposal_digest"] = json!(fake_digest);
    let _ = post_task_stigmergic_note(
        State(state.clone()),
        Path(task_id),
        headers.clone(),
        Json(PostStigmergicNoteBody {
            text: "promoted instruction".to_string(),
            actor: "candidate-a".to_string(),
            meta: Some(fake_meta),
        }),
    )
    .await
    .expect("ordinary note may carry arbitrary metadata");
    let mut fake_promotion = promoted_overlay(source_run_id, "other-agent", None, true);
    let fake_apply = fake_promotion.apply.as_mut().expect("overlay apply");
    fake_apply.overlay_id = Some("forged-note".to_string());
    fake_apply.meta.as_mut().expect("overlay meta")["overlay_id"] = json!("forged-note");
    let forged_note = post_task_harness_overlay(
        State(state.clone()),
        Path(task_id),
        reviewer_headers.clone(),
        Json(fake_promotion),
    )
    .await
    .expect_err("ordinary context notes cannot forge proposal authority");
    assert_eq!(forged_note.0, StatusCode::CONFLICT);

    let _ = post_task_harness_overlay(
        State(state.clone()),
        Path(task_id),
        candidate_human_headers.clone(),
        Json(promoted_overlay(
            source_run_id,
            &candidate_principal,
            None,
            false,
        )),
    )
    .await
    .expect("authenticated proposer records the exact overlay first");

    let missing = post_task_harness_overlay(
        State(state.clone()),
        Path(task_id),
        HeaderMap::new(),
        Json(promoted_overlay(
            source_run_id,
            &candidate_principal,
            Some("operator"),
            true,
        )),
    )
    .await
    .expect_err("promotion cannot rely on an unauthenticated operator string");
    assert_eq!(missing.0, StatusCode::UNAUTHORIZED);

    let forged = post_task_harness_overlay(
        State(state.clone()),
        Path(task_id),
        candidate_human_headers.clone(),
        Json(promoted_overlay(
            source_run_id,
            &candidate_principal,
            Some("operator"),
            true,
        )),
    )
    .await
    .expect_err("submitted verifier cannot replace the token principal");
    assert_eq!(forged.0, StatusCode::FORBIDDEN);

    let self_review = post_task_harness_overlay(
        State(state.clone()),
        Path(task_id),
        candidate_human_headers.clone(),
        Json(promoted_overlay(
            source_run_id,
            &candidate_principal,
            None,
            true,
        )),
    )
    .await
    .expect_err("the authenticated proposer cannot promote its own artifact");
    assert_eq!(self_review.0, StatusCode::FORBIDDEN);
    let proposer_human_identity_id: Uuid = sqlx::query_scalar(
        r#"SELECT human_identity_id
             FROM company_human_memberships
            WHERE company_id=$1 AND id=$2"#,
    )
    .bind(company_id)
    .bind(candidate_membership_id)
    .fetch_one(&pool)
    .await
    .expect("proposal human identity");
    sqlx::query("UPDATE human_identities SET display_name='Candidate renamed' WHERE id=$1")
        .bind(proposer_human_identity_id)
        .execute(&pool)
        .await
        .expect("rename proposer human identity");
    let renamed_self_review = post_task_harness_overlay(
        State(state),
        Path(task_id),
        candidate_human_headers,
        Json(promoted_overlay(
            source_run_id,
            &candidate_principal,
            None,
            true,
        )),
    )
    .await
    .expect_err("renaming the proposer cannot bypass immutable distinctness");
    assert_eq!(renamed_self_review.0, StatusCode::FORBIDDEN);
    assert_eq!(
        renamed_self_review.1 .0["error"],
        "separate_verifier_required"
    );

    let mut tampered = promoted_overlay(source_run_id, &candidate_principal, None, true);
    tampered.apply.as_mut().expect("overlay apply").text = "different instruction".to_string();
    let payload_forgery = post_task_harness_overlay(
        State(ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-promoted-overlay-payload-forgery"),
            Some(pool.clone()),
        )),
        Path(task_id),
        reviewer_headers.clone(),
        Json(tampered),
    )
    .await
    .expect_err("promotion must match the exact recorded proposal payload");
    assert_eq!(payload_forgery.0, StatusCode::CONFLICT);

    let forged_proposer = post_task_harness_overlay(
        State(ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-promoted-overlay-proposer-forgery"),
            Some(pool.clone()),
        )),
        Path(task_id),
        reviewer_headers.clone(),
        Json(promoted_overlay(source_run_id, "attacker", None, true)),
    )
    .await
    .expect_err("submitted proposer cannot replace the source-run principal");
    assert_eq!(forged_proposer.0, StatusCode::FORBIDDEN);

    let _ = post_task_harness_overlay(
        State(ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-promoted-overlay-verifier-success"),
            Some(pool.clone()),
        )),
        Path(task_id),
        reviewer_headers,
        Json(promoted_overlay(
            source_run_id,
            &candidate_principal,
            None,
            true,
        )),
    )
    .await
    .expect("distinct authenticated reviewer succeeds");
    let SqlxJson(notes): SqlxJson<Value> =
        sqlx::query_scalar("SELECT context_notes FROM tasks WHERE id=$1")
            .bind(task_id)
            .fetch_one(&pool)
            .await
            .expect("stored overlay");
    assert_eq!(
        notes
            .as_array()
            .and_then(|items| items.last())
            .and_then(|item| item.pointer("/meta/verified_by"))
            .and_then(Value::as_str),
        Some(reviewer_principal.as_str())
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn task_mutations_require_principal_token_when_policy_requires_it(pool: PgPool) {
    let (company_id, task_id) = test_company_and_task(&pool, "task-mutation-auth").await;
    seed_active_test_agent(&pool, company_id, "attacker").await;
    sqlx::query(
        r#"UPDATE companies
           SET metadata = jsonb_set(
               metadata,
               '{work_package_policy}',
               COALESCE(metadata->'work_package_policy', '{}'::jsonb)
                   || jsonb_build_object('require_principal_token', true),
               true
           )
           WHERE id = $1"#,
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .unwrap();
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-task-mutation-auth"),
        Some(pool),
    );

    let cases = [
        (
            "sla",
            Method::PATCH,
            format!("/api/company/tasks/{task_id}/sla"),
            json!({}),
        ),
        (
            "requires-human",
            Method::POST,
            format!("/api/company/tasks/{task_id}/requires-human"),
            json!({"requires_human": true, "actor": "attacker"}),
        ),
        (
            "checkout",
            Method::POST,
            format!("/api/company/tasks/{task_id}/checkout"),
            json!({"agent_ref": "attacker"}),
        ),
        (
            "release",
            Method::POST,
            format!("/api/company/tasks/{task_id}/release"),
            json!({"actor": "attacker"}),
        ),
        (
            "state",
            Method::PATCH,
            format!("/api/company/tasks/{task_id}/state"),
            json!({"state": "done", "actor": "attacker"}),
        ),
        (
            "terminal-break-glass",
            Method::POST,
            format!("/api/company/tasks/{task_id}/terminal-break-glass"),
            json!({
                "state":"done",
                "expected_run_id":Uuid::nil(),
                "reason":"unauthorized test",
                "idempotency_key":"unauthorized-break-glass",
                "actor":"attacker"
            }),
        ),
        (
            "blocker",
            Method::PATCH,
            format!("/api/company/tasks/{task_id}/blocker"),
            json!({"actor": "attacker"}),
        ),
        (
            "stigmergic-note",
            Method::POST,
            format!("/api/company/tasks/{task_id}/stigmergic-note"),
            json!({"text": "attacker note", "actor": "attacker"}),
        ),
        (
            "harness-overlay",
            Method::POST,
            format!("/api/company/tasks/{task_id}/harness-overlay"),
            json!({"clear": true}),
        ),
        (
            "spawn-rule",
            Method::POST,
            format!("/api/company/companies/{company_id}/spawn-rules"),
            json!({"subagent_persona": "attacker"}),
        ),
        (
            "handoff",
            Method::POST,
            format!("/api/company/companies/{company_id}/tasks/{task_id}/handoffs"),
            json!({"from_agent": "attacker", "to_agent": "victim"}),
        ),
        (
            "decision",
            Method::POST,
            format!("/api/company/tasks/{task_id}/decision"),
            json!({"decision_mode": "auto", "actor": "attacker"}),
        ),
        (
            "delete",
            Method::DELETE,
            format!("/api/company/companies/{company_id}/tasks/{task_id}"),
            Value::Null,
        ),
    ];

    let mut failures = Vec::new();
    for (name, method, uri, body) in cases {
        let request = Request::builder()
            .method(method)
            .uri(uri.as_str())
            .header("content-type", "application/json")
            .body(if body.is_null() {
                Body::empty()
            } else {
                Body::from(body.to_string())
            })
            .unwrap();
        let status = router()
            .with_state(state.clone())
            .oneshot(request)
            .await
            .unwrap()
            .status();
        if status != StatusCode::UNAUTHORIZED {
            failures.push(format!("{name}: expected 401, got {status}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));

    let principal_id = sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO agent_bindings (company_id,label,runtime_kind) VALUES ($1,'task-admin','test') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(state.company_db.as_ref().unwrap())
    .await
    .unwrap();
    let token = "hsmp_task_mutation_authenticated_test_token";
    sqlx::query(
        "INSERT INTO company_principal_tokens (company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES ($1,'task-admin',$2,'test','agent_binding',$3)",
    )
    .bind(company_id)
    .bind(super::super::work_package_governance::hash_principal_token(token))
    .bind(principal_id)
    .execute(state.company_db.as_ref().unwrap())
    .await
    .unwrap();
    // tbh.1 fail-closed default: the authenticated half of this test needs a
    // delegation too. Grantee kind is agent_binding here (matched on label),
    // not company_agent — the delegation lookup supports both.
    {
        let pool = state.company_db.as_ref().unwrap();
        let grantor_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'delegation-root','owner','active') ON CONFLICT(company_id,name) DO UPDATE SET status='active', role='owner' RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap();
        sqlx::query(
            r#"INSERT INTO company_delegations
               (company_id,grantor,grantee,action_scope,expires_at,
                grantor_kind,grantor_id,grantee_kind,grantee_id)
               VALUES ($1,'delegation-root','task-admin',$2,now()+interval '1 hour',
                       'company_agent',$3,'agent_binding',$4)"#,
        )
        .bind(company_id)
        .bind(super::super::work_package_governance::SCOPE_TASKS)
        .bind(grantor_id)
        .bind(principal_id)
        .execute(pool)
        .await
        .unwrap();
    }
    let request = Request::builder()
        .method(Method::PATCH)
        .uri(format!("/api/company/tasks/{task_id}/sla"))
        .header("content-type", "application/json")
        .header(
            super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            token,
        )
        .body(Body::from(json!({"priority": 7}).to_string()))
        .unwrap();
    let status = router()
        .with_state(state.clone())
        .oneshot(request)
        .await
        .unwrap()
        .status();
    assert_eq!(status, StatusCode::OK);
    let origin = sqlx::query_scalar::<_, String>(
        "SELECT origin FROM governance_events WHERE company_id=$1 AND action='task_sla_updated' ORDER BY created_at DESC LIMIT 1",
    )
    .bind(company_id)
    .fetch_one(state.company_db.as_ref().unwrap())
    .await
    .unwrap();
    assert_eq!(origin, "system");

    let request = Request::builder()
        .method(Method::POST)
        .uri(format!(
            "/api/company/companies/{company_id}/tasks/{task_id}/handoffs"
        ))
        .header("content-type", "application/json")
        .header(
            super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            token,
        )
        .body(Body::from(
            json!({"from_agent":"someone-else","to_agent":"target"}).to_string(),
        ))
        .unwrap();
    let status = router()
        .with_state(state.clone())
        .oneshot(request)
        .await
        .unwrap()
        .status();
    assert_eq!(status, StatusCode::FORBIDDEN);

    let _ = release_task(
        State(state.clone()),
        Path(task_id),
        Json(ReleaseBody {
            actor: "worker-runtime".into(),
        }),
    )
    .await
    .unwrap();
    let internal_origin = sqlx::query_scalar::<_, String>(
        "SELECT origin FROM governance_events WHERE company_id=$1 AND action='release_checkout' ORDER BY created_at DESC LIMIT 1",
    )
    .bind(company_id)
    .fetch_one(state.company_db.as_ref().unwrap())
    .await
    .unwrap();
    assert_eq!(internal_origin, "system");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn task_create_context_and_spawn_require_tasks_delegation(pool: PgPool) {
    let (company_id, task_id) = test_company_and_task(&pool, "task-delegation-scope").await;
    sqlx::query("UPDATE companies SET metadata=jsonb_set(metadata,'{work_package_policy}',COALESCE(metadata->'work_package_policy','{}'::jsonb) || jsonb_build_object('enforce_delegation',true),true) WHERE id=$1")
        .bind(company_id).execute(&pool).await.unwrap();
    let mut policy_tx = pool.begin().await.unwrap();
    assert!(delegation_enforced_tx(&mut policy_tx, company_id)
        .await
        .unwrap());
    policy_tx.rollback().await.unwrap();
    let owner_id = sqlx::query_scalar::<_, Uuid>("INSERT INTO company_agents (company_id,name,role) VALUES ($1,'owner','owner') RETURNING id")
        .bind(company_id).fetch_one(&pool).await.unwrap();
    let worker_id = sqlx::query_scalar::<_, Uuid>("INSERT INTO company_agents (company_id,name,role) VALUES ($1,'worker','worker') RETURNING id")
        .bind(company_id).fetch_one(&pool).await.unwrap();
    let token = "hsmp_task_delegation_worker_test_token";
    sqlx::query("INSERT INTO company_principal_tokens (company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES ($1,'worker',$2,'owner','company_agent',$3)")
        .bind(company_id)
        .bind(super::super::work_package_governance::hash_principal_token(token))
        .bind(worker_id).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO task_spawn_rules (company_id,trigger_state,max_subtasks,subagent_persona) VALUES ($1,'open',1,'worker')")
        .bind(company_id).execute(&pool).await.unwrap();
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-task-delegation-scope"),
        Some(pool.clone()),
    );
    let cases = [
        (
            Method::POST,
            format!("/api/company/companies/{company_id}/tasks"),
            json!({"title":"delegated create"}),
        ),
        (
            Method::PATCH,
            format!("/api/company/tasks/{task_id}/context"),
            json!({"specification":"delegated context","actor":"worker"}),
        ),
        (
            Method::POST,
            format!("/api/company/companies/{company_id}/tasks/{task_id}/spawn-subagents"),
            json!({"actor":"worker"}),
        ),
    ];
    for (method, uri, body) in &cases {
        let request = Request::builder()
            .method(method.clone())
            .uri(uri.as_str())
            .header("content-type", "application/json")
            .header(
                super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                token,
            )
            .body(Body::from(body.to_string()))
            .unwrap();
        let status = router()
            .with_state(state.clone())
            .oneshot(request)
            .await
            .unwrap()
            .status();
        assert_eq!(status, StatusCode::FORBIDDEN, "unscoped {uri}");
    }
    sqlx::query("INSERT INTO company_delegations (company_id,grantor,grantee,action_scope,expires_at,grantor_kind,grantor_id,grantee_kind,grantee_id) VALUES ($1,'owner','worker',$2,now()+interval '1 hour','company_agent',$3,'company_agent',$4)")
        .bind(company_id).bind(TASK_MUTATION_SCOPE).bind(owner_id).bind(worker_id).execute(&pool).await.unwrap();
    // Task authority permits context edits; directed work still needs assignments.
    for (method, uri, body) in &cases {
        let mut body = body.clone();
        if uri.ends_with("/tasks") {
            body["actor"] = json!("worker");
            body["checked_out_by"] = json!("worker");
        }
        let request = Request::builder()
            .method(method.clone())
            .uri(uri.as_str())
            .header("content-type", "application/json")
            .header(
                super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                token,
            )
            .body(Body::from(body.to_string()))
            .unwrap();
        let status = router()
            .with_state(state.clone())
            .oneshot(request)
            .await
            .unwrap()
            .status();
        if uri.ends_with("/context") {
            assert!(
                status.is_success(),
                "tasks scope permits context edits: {uri}"
            );
        } else {
            assert_eq!(
                status,
                StatusCode::FORBIDDEN,
                "tasks scope must not assign work: {uri}"
            );
        }
    }
    let create_refusals: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='task_create_refused' AND payload#>>'{detail,scope}'=$2",
    ).bind(company_id).bind(TASK_ASSIGNMENT_SCOPE).fetch_one(&pool).await.unwrap();
    assert_eq!(create_refusals, 1, "directed creation refusal is receipted");
    let spawn_refusals: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM task_events WHERE company_id=$1 AND task_id=$2 AND event_type='dispatch_refused' AND payload#>>'{detail,route}'='spawn_subagents'",
    ).bind(company_id).bind(task_id).fetch_one(&pool).await.unwrap();
    assert_eq!(spawn_refusals, 1, "assignment refusal survives rollback");
    let children: i64 = sqlx::query_scalar("SELECT count(*) FROM tasks WHERE parent_task_id=$1")
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(children, 0, "refused spawn creates no children");
    delegate_assignment_scope(&pool, company_id, "worker", worker_id).await;
    for (method, uri, mut body) in cases {
        if uri.ends_with("/context") {
            continue;
        }
        if uri.ends_with("/tasks") {
            body["actor"] = json!("worker");
            body["checked_out_by"] = json!("sk_live_task_assignment_secret_123456789");
        }
        let request = Request::builder()
            .method(method)
            .uri(uri.as_str())
            .header("content-type", "application/json")
            .header(
                super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                token,
            )
            .body(Body::from(body.to_string()))
            .unwrap();
        let status = router()
            .with_state(state.clone())
            .oneshot(request)
            .await
            .unwrap()
            .status();
        assert!(status.is_success(), "delegated {uri}: {status}");
    }
    let children: i64 = sqlx::query_scalar("SELECT count(*) FROM tasks WHERE parent_task_id=$1")
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(children, 1, "authorized spawn creates exactly one child");
    let leaked: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM tasks WHERE company_id=$1 AND checked_out_by LIKE '%sk_live_task_assignment_secret%')")
        .bind(company_id).fetch_one(&pool).await.unwrap();
    assert!(!leaked);
    let stored_assignment = sqlx::query_scalar::<_, Option<String>>(
        "SELECT checked_out_by FROM tasks WHERE company_id=$1 AND title='delegated create'",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(stored_assignment.as_deref(), Some("[redacted]"));
    let governed_receipts = sqlx::query_scalar::<_, i64>(
        r#"SELECT count(*) FROM governance_events
           WHERE company_id=$1
             AND action IN ('task_created','task_context_updated','task_spawn_subagents')
             AND payload#>>'{governance,scope}'=$2
             AND payload#>>'{governance,delegation,mode}'='delegated'
             AND origin='system'"#,
    )
    .bind(company_id)
    .bind(TASK_MUTATION_SCOPE)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(governed_receipts, 3);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn task_context_metadata_version_is_an_optimistic_concurrency_fence(pool: PgPool) {
    let (company_id, task_id) = test_company_and_task(&pool, "task-context-metadata-cas").await;
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-task-context-metadata-cas"),
        Some(pool.clone()),
    );
    let token = owner_headers(&pool, company_id, "owner").await;
    let token_value = token
        .get(super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER)
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    let request = |expected_version: i64, specification: &str| {
        Request::builder()
            .method(Method::PATCH)
            .uri(format!("/api/company/tasks/{task_id}/context"))
            .header("content-type", "application/json")
            .header(
                super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                token_value.as_str(),
            )
            .body(Body::from(
                json!({
                    "specification": specification,
                    "expected_version": expected_version,
                    "actor": "owner"
                })
                .to_string(),
            ))
            .unwrap()
    };

    let first = router()
        .with_state(state.clone())
        .oneshot(request(1, "first context"))
        .await
        .unwrap();
    let first_status = first.status();
    let first_body: Value =
        serde_json::from_slice(&to_bytes(first.into_body(), 1024 * 1024).await.unwrap()).unwrap();
    assert_eq!(first_status, StatusCode::OK);
    assert_eq!(first_body["aggregate_version"], 2);

    let stale = router()
        .with_state(state)
        .oneshot(request(1, "stale context"))
        .await
        .unwrap();
    let stale_status = stale.status();
    let stale_body: Value =
        serde_json::from_slice(&to_bytes(stale.into_body(), 1024 * 1024).await.unwrap()).unwrap();
    assert_eq!(stale_status, StatusCode::CONFLICT);
    assert_eq!(stale_body["code"], "task_metadata_version_stale");

    let specification: String = sqlx::query_scalar("SELECT specification FROM tasks WHERE id=$1")
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    let event_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_task_metadata_events WHERE company_id=$1 AND task_id=$2",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(specification, "first context");
    assert_eq!(event_count, 2);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn task_metadata_read_endpoint_returns_replayed_snapshot_and_version(pool: PgPool) {
    let (company_id, task_id) = test_company_and_task(&pool, "task-metadata-read").await;
    sqlx::query("UPDATE tasks SET title='replayed title', specification='replayed specification' WHERE id=$1")
        .bind(task_id)
        .execute(&pool)
        .await
        .unwrap();
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-task-metadata-read"),
        Some(pool),
    );
    let response = router()
        .with_state(state)
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri(format!("/api/company/tasks/{task_id}/metadata"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let body: Value =
        serde_json::from_slice(&to_bytes(response.into_body(), 1024 * 1024).await.unwrap())
            .unwrap();
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["company_id"], company_id.to_string());
    assert_eq!(body["task_id"], task_id.to_string());
    assert_eq!(body["aggregate_version"], 2);
    assert_eq!(body["deleted"], false);
    assert_eq!(body["metadata"]["title"], "replayed title");
    assert_eq!(body["metadata"]["specification"], "replayed specification");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn harness_constitution_spawned_subagent_cannot_delegate(pool: PgPool) {
    let (company_id, root_task_id) =
        test_company_and_task(&pool, "nested-subagent-spawn-forbidden").await;
    sqlx::query(
        "INSERT INTO task_spawn_rules (company_id,trigger_state,max_subtasks,subagent_persona) VALUES ($1,'open',1,'worker')",
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .unwrap();
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-nested-subagent-spawn"),
        Some(pool.clone()),
    );
    let headers = owner_headers(&pool, company_id, "operator").await;
    let spawned = spawn_subagent_tasks(
        State(state.clone()),
        headers.clone(),
        Path((company_id, root_task_id)),
        Json(SpawnSubagentsBody {
            actor: "operator".into(),
        }),
    )
    .await
    .expect("root task may spawn one level");
    let child_id = spawned.0["spawned"][0]["id"]
        .as_str()
        .and_then(|value| Uuid::parse_str(value).ok())
        .expect("spawned child id");

    let refusal = spawn_subagent_tasks(
        State(state.clone()),
        headers.clone(),
        Path((company_id, child_id)),
        Json(SpawnSubagentsBody {
            actor: "operator".into(),
        }),
    )
    .await
    .expect_err("subagent must not spawn another subagent");
    assert_eq!(refusal.0, StatusCode::CONFLICT);
    assert_eq!(refusal.1 .0["code"], "nested_subagent_spawn_forbidden");

    let create_request = Request::builder()
        .method(Method::POST)
        .uri(format!("/api/company/companies/{company_id}/tasks"))
        .header("content-type", "application/json")
        .header(
            super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            headers
                .get(super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER)
                .unwrap()
                .clone(),
        )
        .body(Body::from(
            json!({
                "title":"delegation bypass",
                "execution_task_id":child_id,
                "due_at":"2026-08-02T12:00:00Z",
                "priority":50
            })
            .to_string(),
        ))
        .unwrap();
    let create_status = router()
        .with_state(state)
        .oneshot(create_request)
        .await
        .unwrap()
        .status();
    assert_eq!(create_status, StatusCode::CONFLICT);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn keyed_task_create_handoff_and_requires_human_do_not_repeat_mutations(pool: PgPool) {
    let (company_id, task_id) = test_company_and_task(&pool, "task-retry-idempotency").await;
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-task-retry-idempotency"),
        Some(pool.clone()),
    );
    // tbh.1 fail-closed default: these routes go through the full router,
    // so each request must carry a governed principal token. The handoff
    // route additionally requires the authenticated actor to be the sender
    // or an owner/admin, so this operator is seeded privileged.
    let governed = governed_task_headers(&pool, company_id, "operator").await;
    sqlx::query("UPDATE company_agents SET role='owner' WHERE company_id=$1 AND name='operator'")
        .bind(company_id)
        .execute(&pool)
        .await
        .unwrap();
    let principal_token = governed
        .get(super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER)
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    let cases = [
        (
            "create",
            Method::POST,
            format!("/api/company/companies/{company_id}/tasks"),
            json!({"title":"one keyed task"}),
        ),
        (
            "handoff",
            Method::POST,
            format!("/api/company/companies/{company_id}/tasks/{task_id}/handoffs"),
            json!({"from_agent":"sender","to_agent":"recipient"}),
        ),
        (
            "checkout",
            Method::POST,
            format!("/api/company/tasks/{task_id}/checkout"),
            json!({"agent_ref":"operator","ttl_sec":3600}),
        ),
        (
            "requires-human",
            Method::POST,
            format!("/api/company/tasks/{task_id}/requires-human"),
            json!({"requires_human":true,"reason":"keyed"}),
        ),
    ];
    for (name, method, uri, body) in cases {
        for expected in [StatusCode::CREATED, StatusCode::CONFLICT] {
            let request = Request::builder()
                .method(method.clone())
                .uri(uri.as_str())
                .header("content-type", "application/json")
                .header("Idempotency-Key", format!("{name}-key"))
                .header(
                    super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                    principal_token.as_str(),
                )
                .body(Body::from(body.to_string()))
                .unwrap();
            let status = router()
                .with_state(state.clone())
                .oneshot(request)
                .await
                .unwrap()
                .status();
            let expected =
                if matches!(name, "create" | "handoff") && expected == StatusCode::CREATED {
                    StatusCode::CREATED
                } else if expected == StatusCode::CREATED {
                    StatusCode::OK
                } else {
                    expected
                };
            assert_eq!(status, expected, "{name}");
        }
    }
    let created: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM tasks WHERE company_id=$1 AND title='one keyed task'",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let handoffs: i64 =
        sqlx::query_scalar("SELECT count(*) FROM task_handoffs WHERE company_id=$1 AND task_id=$2")
            .bind(company_id)
            .bind(task_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    let reason: Option<String> = sqlx::query_scalar("SELECT status_reason FROM tasks WHERE id=$1")
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    let checkout_events: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM governance_events WHERE subject_id=$1 AND subject_type='task' AND action='task_checkout_agent_profile'",
    ).bind(task_id.to_string()).fetch_one(&pool).await.unwrap();
    assert_eq!(
        checkout_events, 1,
        "keyed checkout claims the task exactly once"
    );
    assert_eq!(created, 1);
    assert_eq!(handoffs, 1);
    assert_eq!(
        reason
            .unwrap_or_default()
            .matches("human_queue:keyed")
            .count(),
        1
    );
}

/// Review finding AG-3: `role` on a model-backed agent is a job title, not
/// authority. This admin-titled agent is wired to a model adapter and is
/// deliberately NOT the handoff sender, so success can only come from the
/// owner/admin clause — which the guard must refuse.
#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn a_model_backed_admin_cannot_create_a_handoff_for_another_sender(pool: PgPool) {
    let (company_id, task_id) = test_company_and_task(&pool, "model-admin-handoff-authority").await;
    let headers = governed_task_headers(&pool, company_id, "model-admin").await;
    sqlx::query(
        "UPDATE company_agents SET role='admin', adapter_type='claude_code' WHERE company_id=$1 AND name='model-admin'",
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .expect("wire the admin-titled agent to a model adapter");
    let model_admin_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM company_agents WHERE company_id=$1 AND name='model-admin'",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("model-admin id");
    delegate_assignment_scope(&pool, company_id, "model-admin", model_admin_id).await;
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-model-admin-handoff-authority"),
        Some(pool.clone()),
    );
    let body = || PostTaskHandoffBody {
        from_agent: "alice".into(),
        to_agent: "bob".into(),
        handoff_contract: json!({}),
        review_contract: json!({}),
        notes: String::new(),
    };

    let refused = post_task_handoff(
        State(state.clone()),
        Path((company_id, task_id)),
        headers.clone(),
        Json(body()),
    )
    .await
    .expect_err("a model-backed admin carries no handoff-creation authority for another sender");
    assert_eq!(refused.0, StatusCode::FORBIDDEN);
    assert_eq!(
        refused.1["error"],
        "only the handoff sender or an authenticated owner/admin may create a handoff"
    );
    let receipt: Value = sqlx::query_scalar(
        "SELECT payload FROM task_events WHERE company_id=$1 AND task_id=$2 AND event_type='dispatch_refused' ORDER BY created_at DESC LIMIT 1",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("handoff authority refusal receipt");
    assert_eq!(receipt["reason"], "handoff_sender_or_owner_admin_required");
    let handoff_count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM task_handoffs WHERE company_id=$1 AND task_id=$2")
            .bind(company_id)
            .bind(task_id)
            .fetch_one(&pool)
            .await
            .expect("count");
    assert_eq!(handoff_count, 0, "the refused handoff leaves no row behind");

    // Positive control: clearing the adapter wiring alone restores this
    // admin-titled agent's authority to create a handoff on someone else's
    // behalf, isolating the guard as the only difference.
    sqlx::query(
        "UPDATE company_agents SET adapter_type=NULL WHERE company_id=$1 AND name='model-admin'",
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .expect("clear adapter wiring");
    let created = post_task_handoff(
        State(state),
        Path((company_id, task_id)),
        headers,
        Json(body()),
    )
    .await
    .expect("a human-titled admin may create a handoff for another sender");
    assert_eq!(created.0, StatusCode::CREATED);
    assert_eq!(created.1["handoff"]["from_agent"], "alice");
    assert_eq!(created.1["handoff"]["to_agent"], "bob");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn checkout_snapshot_failure_rolls_back_checkout(pool: PgPool) {
    let (company_id, task_id) = test_company_and_task(&pool, "checkout-snapshot-atomic").await;
    seed_active_test_agent(&pool, company_id, "worker").await;
    sqlx::query("DROP TABLE task_run_snapshots")
        .execute(&pool)
        .await
        .unwrap();
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-checkout-snapshot-atomic"),
        Some(pool.clone()),
    );
    let governed = governed_task_headers(&pool, company_id, "worker").await;
    let result = checkout_task(
        State(state),
        Path(task_id),
        governed.clone(),
        Json(CheckoutBody {
            agent_ref: "worker".into(),
            ttl_sec: 3600,
        }),
    )
    .await;
    assert_eq!(result.unwrap_err().0, StatusCode::INTERNAL_SERVER_ERROR);
    let checkout: Option<String> =
        sqlx::query_scalar("SELECT checked_out_by FROM tasks WHERE id=$1")
            .bind(task_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(checkout.is_none());
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn checkout_refuses_unfinished_dependency_and_records_reason(pool: PgPool) {
    let (company_id, task_id) = test_company_and_task(&pool, "checkout-dependency-gate").await;
    seed_active_test_agent(&pool, company_id, "worker").await;
    let predecessor: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Required predecessor','open',2) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO task_dependencies(company_id,task_id,depends_on_task_id,created_by) VALUES($1,$2,$3,'test')",
    )
    .bind(company_id)
    .bind(task_id)
    .bind(predecessor)
    .execute(&pool)
    .await
    .unwrap();
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-checkout-dependency-gate"),
        Some(pool.clone()),
    );
    let governed = governed_task_headers(&pool, company_id, "worker").await;
    let refused = checkout_task(
        State(state.clone()),
        Path(task_id),
        governed.clone(),
        Json(CheckoutBody {
            agent_ref: "worker".into(),
            ttl_sec: 3600,
        }),
    )
    .await
    .unwrap_err();
    assert_eq!(refused.0, StatusCode::CONFLICT);
    assert_eq!(refused.1 .0["reason"], "dependency_blocked");
    let task_state: String = sqlx::query_scalar("SELECT state FROM tasks WHERE id=$1")
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(task_state, "open");
    let receipts: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM governance_events WHERE company_id=$1 AND subject_id=$2 AND action='task_admission_refused' AND payload->>'reason'='dependency_blocked'",
    )
    .bind(company_id)
    .bind(task_id.to_string())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(receipts, 1);

    sqlx::query("UPDATE tasks SET state='done' WHERE id=$1")
        .bind(predecessor)
        .execute(&pool)
        .await
        .unwrap();
    let admitted = checkout_task(
        State(state),
        Path(task_id),
        governed.clone(),
        Json(CheckoutBody {
            agent_ref: "worker".into(),
            ttl_sec: 3600,
        }),
    )
    .await
    .unwrap();
    assert_eq!(admitted.0["task"]["state"], "in_progress");
    assert_eq!(
        admitted.0["agent_run_profile"]["resolved"],
        serde_json::Value::Bool(true)
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn task_creation_redacts_input_and_stamps_governance_context(pool: PgPool) {
    let company_id = sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO companies (slug, display_name) VALUES ('task-governance', 'Task Governance') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-task-governance"),
        Some(pool.clone()),
    );
    let governed = governed_task_headers(&pool, company_id, "operator").await;
    let operator_id: Uuid =
        sqlx::query_scalar("SELECT id FROM company_agents WHERE company_id=$1 AND name='operator'")
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    delegate_assignment_scope(&pool, company_id, "operator", operator_id).await;
    // A real credential shape (known prefix): scrubbed from functional fields
    // and receipts by deterministic redaction. Legitimate high-entropy
    // identifiers (addresses, hashes) are intentionally preserved — see the
    // redact_text unit tests in work_package_governance.
    let secret = "sk_live_aB3dE9fG2hJ8kL4mN7pQ1rS5tU0vW6xY";
    let created = create_task(
        State(state),
        Path(company_id),
        governed.clone(),
        Json(CreateTaskBody {
            title: format!("Investigate {secret}"),
            specification: Some(format!("Trace the failing integration with {secret}.")),
            workspace_attachment_paths: None,
            capability_refs: None,
            source: Some("operator".into()),
            source_ref: None,
            intent: None,
            project_hint: None,
            customer_hint: None,
            evidence_refs: None,
            dedupe_keys: None,
            tags: None,
            primary_goal_id: None,
            project_id: None,
            owner_persona: Some("operator".into()),
            actor: None,
            checked_out_by: None,
            parent_task_id: None,
            execution_task_id: None,
            spawned_by_rule_id: None,
            blocked_by_task_id: None,
            due_at: None,
            priority: None,
            task_type_key: None,
        }),
    )
    .await
    .expect("task created")
    .1;
    assert!(!created["task"]["title"].as_str().unwrap().contains(secret));
    let payload = sqlx::query_scalar::<_, SqlxJson<Value>>(
        "SELECT payload FROM governance_events WHERE company_id=$1 AND action='task_created' ORDER BY created_at DESC LIMIT 1",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap()
    .0;
    assert!(!payload.to_string().contains(secret));
    // tbh.1 fail-closed default: task creation now requires a governed
    // principal, so the receipt records a registered agent. The old
    // "unverified" actor_kind was only reachable while a tokenless caller
    // could still mutate — that posture is gone.
    assert_eq!(
        payload["governance"]["identity"]["actor_kind"],
        json!("registered_agent")
    );
    assert!(payload["governance"]["auth_mode"].is_string());
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn duplicate_task_decision_does_not_mutate_task(pool: PgPool) {
    let (company_id, task_id) = test_company_and_task(&pool, "task-idempotency").await;
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-task-idempotency"),
        Some(pool.clone()),
    );
    let mut headers = human_owner_headers(&pool, company_id, "operator").await;
    headers.insert("Idempotency-Key", "same-decision".parse().unwrap());

    let _ = post_task_decision(
        State(state.clone()),
        headers.clone(),
        Path(task_id),
        Json(PostTaskDecisionBody {
            decision_mode: "auto".into(),
            actor: "operator".into(),
            reason: "first".into(),
            webauthn_ceremony_id: None,
            webauthn_response: None,
        }),
    )
    .await
    .expect("first decision succeeds");

    let duplicate = post_task_decision(
        State(state),
        headers,
        Path(task_id),
        Json(PostTaskDecisionBody {
            decision_mode: "blocked".into(),
            actor: "operator".into(),
            reason: "must not apply".into(),
            webauthn_ceremony_id: None,
            webauthn_response: None,
        }),
    )
    .await;
    let duplicate_error = duplicate.unwrap_err();
    assert_eq!(
        duplicate_error.0,
        StatusCode::CONFLICT,
        "duplicate decision refusal: {}",
        duplicate_error.1 .0
    );
    let stored: (String, Option<String>) =
        sqlx::query_as("SELECT state, status_reason FROM tasks WHERE id=$1 AND company_id=$2")
            .bind(task_id)
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(stored.0, "open");
    assert_eq!(stored.1.as_deref(), Some("policy:auto:first"));
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn recovery_proposal_decisions_append_atomic_lifecycle_events(pool: PgPool) {
    let (company_id, failed_task_id) =
        test_company_and_task(&pool, "recovery-decision-events").await;
    use super::super::task_state::{transition_tx, TaskState};
    let mut tx = pool.begin().await.expect("begin failed checkout");
    transition_tx(
        &mut tx,
        failed_task_id,
        company_id,
        Some(TaskState::Open),
        TaskState::InProgress,
        "failed-worker",
        "checkout",
    )
    .await
    .expect("claim retryable task");
    sqlx::query(
        r#"UPDATE tasks
              SET checked_out_by='failed-worker',
                  checked_out_until=now()+interval '1 hour',
                  updated_at=now()-interval '10 minutes'
            WHERE company_id=$1 AND id=$2"#,
    )
    .bind(company_id)
    .bind(failed_task_id)
    .execute(&mut *tx)
    .await
    .expect("seed retryable failed task state");
    tx.commit().await.expect("commit failed checkout");
    sqlx::query(
        r#"INSERT INTO agent_runs(company_id,task_id,external_system,status,summary,finished_at)
           VALUES($1,$2,'hsm_auto','error','fixture failure',clock_timestamp())"#,
    )
    .bind(company_id)
    .bind(failed_task_id)
    .execute(&pool)
    .await
    .expect("seed failed run evidence");
    let approved_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO tasks(company_id,title,state,display_number,parent_task_id,
                              requires_human,capability_refs)
           VALUES($1,'Approve recovery','waiting_admin',2,$2,true,
                  '[{"kind":"replanner","ref":"replan_proposal","role":"advisory"}]')
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(failed_task_id)
    .fetch_one(&pool)
    .await
    .expect("approved proposal");
    let refused_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO tasks(company_id,title,state,display_number,parent_task_id,
                              requires_human,capability_refs)
           VALUES($1,'Refuse recovery','waiting_admin',3,$2,true,
                  '[{"kind":"replanner","ref":"replan_proposal","role":"advisory"}]')
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(failed_task_id)
    .fetch_one(&pool)
    .await
    .expect("refused proposal");
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-recovery-decision-events"),
        Some(pool.clone()),
    );
    let headers = human_owner_headers(&pool, company_id, "owner").await;

    let approved = post_task_decision(
        State(state.clone()),
        headers.clone(),
        Path(approved_id),
        Json(PostTaskDecisionBody {
            decision_mode: "auto".into(),
            actor: "owner".into(),
            reason: "retry".into(),
            webauthn_ceremony_id: None,
            webauthn_response: None,
        }),
    )
    .await
    .expect("approve recovery");
    assert_eq!(approved.0["task"]["state"], "in_progress");
    assert_eq!(approved.0["task"]["requires_human"], false);
    let _ = post_task_decision(
        State(state),
        headers,
        Path(refused_id),
        Json(PostTaskDecisionBody {
            decision_mode: "blocked".into(),
            actor: "owner".into(),
            reason: "operator refused stale recovery".into(),
            webauthn_ceremony_id: None,
            webauthn_response: None,
        }),
    )
    .await
    .expect("refuse recovery");

    let events: Vec<(Uuid, String, String)> = sqlx::query_as(
        r#"SELECT task_id,event_type,actor FROM task_events
           WHERE task_id=ANY($1) ORDER BY task_id,event_type"#,
    )
    .bind(vec![approved_id, refused_id])
    .fetch_all(&pool)
    .await
    .expect("decision events");
    assert!(events.contains(&(
        approved_id,
        "recovery_proposal_approved".to_string(),
        "owner".to_string()
    )));
    assert!(events.contains(&(
        refused_id,
        "recovery_proposal_refused".to_string(),
        "owner".to_string()
    )));
    let queued: (String, String, i32) = sqlx::query_as(
        "SELECT action,status,attempt_count FROM company_recovery_execution_outbox WHERE proposal_task_id=$1",
    )
    .bind(approved_id)
    .fetch_one(&pool)
    .await
    .expect("approved recovery was enqueued atomically");
    assert_eq!(queued, ("retry".into(), "pending".into(), 0));

    super::super::replanner::replanner_tick(&pool)
        .await
        .expect("automatic recovery drain");
    super::super::replanner::replanner_tick(&pool)
        .await
        .expect("idempotent automatic recovery drain");
    let settled: (String, String, i32, Option<Uuid>) = sqlx::query_as(
        r#"SELECT proposal.state,outbox.status,outbox.attempt_count,outbox.lease_generation
             FROM tasks proposal
             JOIN company_recovery_execution_outbox outbox
               ON outbox.proposal_task_id=proposal.id
            WHERE proposal.id=$1"#,
    )
    .bind(approved_id)
    .fetch_one(&pool)
    .await
    .expect("settled recovery");
    assert_eq!(settled, ("done".into(), "applied".into(), 1, None));
    let recovered_parent: (
        String,
        Option<String>,
        Option<chrono::DateTime<chrono::Utc>>,
    ) = sqlx::query_as(
        "SELECT state,checked_out_by,checked_out_until FROM tasks WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(failed_task_id)
    .fetch_one(&pool)
    .await
    .expect("recovered parent state");
    assert_eq!(recovered_parent, ("open".into(), None, None));
    let applied_events: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM task_events WHERE task_id=$1 AND event_type='recovery_proposal_applied'",
    )
    .bind(approved_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(applied_events, 1);
    let applied_receipts: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='authored_replan_retry_applied' AND subject_id=$2",
    )
    .bind(company_id)
    .bind(failed_task_id.to_string())
    .fetch_one(&pool)
    .await
    .expect("retry application receipt");
    assert_eq!(applied_receipts, 1);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn human_decision_auto_release_uses_readiness_before_claim_settlement(pool: PgPool) {
    let (company_id, task_id) = test_company_and_task(&pool, "decision-linked-readiness").await;
    crate::company_os::bead_correlation::link_bead_to_task(
        &pool,
        company_id,
        "hsm-decision-linked-readiness",
        task_id,
        "test",
        "owner",
    )
    .await
    .unwrap();
    sqlx::query("UPDATE tasks SET state='waiting_admin',requires_human=true WHERE id=$1")
        .bind(task_id)
        .execute(&pool)
        .await
        .unwrap();
    let headers = human_owner_headers(&pool, company_id, "owner").await;
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-decision-linked-readiness"),
        Some(pool.clone()),
    );

    let released = post_task_decision(
        State(state),
        headers,
        Path(task_id),
        Json(PostTaskDecisionBody {
            decision_mode: "auto".into(),
            actor: "owner".into(),
            reason: "release linked work for server-owned claim preparation".into(),
            webauthn_ceremony_id: None,
            webauthn_response: None,
        }),
    )
    .await
    .expect("readiness permits release before external claim settlement");

    assert_eq!(released.0["task"]["state"], "open");
    assert_eq!(released.0["task"]["requires_human"], false);
    let claim_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_bead_outbox_operations WHERE company_id=$1 AND task_id=$2",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        claim_count, 0,
        "readiness must not prepare or settle a claim"
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn human_decision_cannot_release_a_dependency_blocked_task(pool: PgPool) {
    let (company_id, task_id) = test_company_and_task(&pool, "decision-dependency-gate").await;
    let predecessor: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'unfinished','open',2) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO task_dependencies(company_id,task_id,depends_on_task_id,created_by) VALUES($1,$2,$3,'test')",
    )
    .bind(company_id)
    .bind(task_id)
    .bind(predecessor)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("UPDATE tasks SET state='waiting_admin',requires_human=true WHERE id=$1")
        .bind(task_id)
        .execute(&pool)
        .await
        .unwrap();
    let headers = human_owner_headers(&pool, company_id, "owner").await;
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-decision-dependency-gate"),
        Some(pool.clone()),
    );
    let denied = post_task_decision(
        State(state),
        headers,
        Path(task_id),
        Json(PostTaskDecisionBody {
            decision_mode: "auto".into(),
            actor: "owner".into(),
            reason: "release".into(),
            webauthn_ceremony_id: None,
            webauthn_response: None,
        }),
    )
    .await
    .unwrap_err();
    assert_eq!(denied.0, StatusCode::CONFLICT);
    assert_eq!(denied.1 .0["reason"], "dependency_blocked");
    let state_and_gate: (String, bool) =
        sqlx::query_as("SELECT state,requires_human FROM tasks WHERE id=$1")
            .bind(task_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(state_and_gate, ("waiting_admin".to_string(), true));
    let refusals: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='task_admission_refused' AND payload->>'reason'='dependency_blocked'",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(refusals, 1);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn direct_in_progress_and_unauthenticated_human_release_are_refused(pool: PgPool) {
    let (_, task_id) = test_company_and_task(&pool, "task-transition-authority").await;
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-task-transition-authority"),
        Some(pool.clone()),
    );
    let direct = patch_task_state(
        State(state.clone()),
        Path(task_id),
        HeaderMap::new(),
        Json(PatchTaskStateBody {
            state: "in_progress".into(),
            actor: "operator".into(),
            ..Default::default()
        }),
    )
    .await
    .unwrap_err();
    assert_eq!(direct.0, StatusCode::CONFLICT);
    sqlx::query("UPDATE tasks SET requires_human=true,state='waiting_admin' WHERE id=$1")
        .bind(task_id)
        .execute(&pool)
        .await
        .unwrap();
    let release = post_task_requires_human(
        State(state),
        Path(task_id),
        HeaderMap::new(),
        Json(PostRequiresHumanBody {
            requires_human: false,
            actor: "forged-owner".into(),
            reason: "release".into(),
        }),
    )
    .await
    .unwrap_err();
    assert_eq!(release.0, StatusCode::UNAUTHORIZED);
    let still_gated: bool = sqlx::query_scalar("SELECT requires_human FROM tasks WHERE id=$1")
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(still_gated);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn direct_authoritative_state_requires_an_authenticated_owner_or_admin(pool: PgPool) {
    let (company_id, task_id) = test_company_and_task(&pool, "task-direct-state-role").await;
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-task-direct-state-role"),
        Some(pool.clone()),
    );
    let worker_headers = principal_headers(&pool, company_id, "worker", "worker").await;
    let denied = patch_task_state(
        State(state.clone()),
        Path(task_id),
        worker_headers,
        Json(PatchTaskStateBody {
            state: "done".into(),
            actor: "worker".into(),
            ..Default::default()
        }),
    )
    .await
    .unwrap_err();
    assert_eq!(denied.0, StatusCode::FORBIDDEN);
    let owner_headers = owner_headers(&pool, company_id, "owner").await;
    let closed = patch_task_state(
        State(state),
        Path(task_id),
        owner_headers,
        Json(PatchTaskStateBody {
            state: "done".into(),
            actor: "owner".into(),
            ..Default::default()
        }),
    )
    .await
    .unwrap();
    assert_eq!(closed.0["task"]["state"], "done");
}

/// Review finding AG-3: `role` on a model-backed agent is a job title, not
/// authority. An admin-titled agent wired to a model adapter is refused a
/// direct authoritative state transition exactly like the plain worker
/// above.
#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn a_model_backed_admin_cannot_direct_authoritative_state(pool: PgPool) {
    let (company_id, task_id) = test_company_and_task(&pool, "model-admin-direct-state-role").await;
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-model-admin-direct-state-role"),
        Some(pool.clone()),
    );
    let headers = principal_headers(&pool, company_id, "model-admin", "admin").await;
    sqlx::query(
        "UPDATE company_agents SET adapter_type='claude_code' WHERE company_id=$1 AND name='model-admin'",
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .expect("wire the admin-titled agent to a model adapter");

    let denied = patch_task_state(
        State(state.clone()),
        Path(task_id),
        headers.clone(),
        Json(PatchTaskStateBody {
            state: "done".into(),
            actor: "model-admin".into(),
            ..Default::default()
        }),
    )
    .await
    .expect_err("a model-backed admin carries no direct task authority");
    assert_eq!(denied.0, StatusCode::FORBIDDEN);
    assert_eq!(
        denied.1["error"],
        "active owner/admin role required for task authority"
    );
    let receipt: Value = sqlx::query_scalar(
        "SELECT payload FROM task_events WHERE company_id=$1 AND task_id=$2 AND event_type='dispatch_refused' ORDER BY created_at DESC LIMIT 1",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("task authority refusal receipt");
    assert_eq!(
        receipt["reason"],
        "active owner/admin role required for task authority"
    );
    let unchanged: String = sqlx::query_scalar("SELECT state FROM tasks WHERE id=$1")
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("state");
    assert_eq!(unchanged, "open");

    // Positive control: clearing the adapter wiring turns this into the
    // exact owner/admin success the sibling test above proves, isolating
    // the guard as the only difference.
    sqlx::query(
        "UPDATE company_agents SET adapter_type=NULL WHERE company_id=$1 AND name='model-admin'",
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .expect("clear adapter wiring");
    let closed = patch_task_state(
        State(state),
        Path(task_id),
        headers,
        Json(PatchTaskStateBody {
            state: "done".into(),
            actor: "model-admin".into(),
            ..Default::default()
        }),
    )
    .await
    .expect("a human-titled admin may direct task authority");
    assert_eq!(closed.0["task"]["state"], "done");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn terminal_state_patch_commits_event_before_the_terminal_authority_fence(pool: PgPool) {
    let (company_id, task_id) =
        test_company_and_task(&pool, "task-terminal-event-authority-order").await;
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-task-terminal-event-authority-order"),
        Some(pool.clone()),
    );
    let headers = owner_headers(&pool, company_id, "owner").await;

    let closed = patch_task_state(
        State(state),
        Path(task_id),
        headers,
        Json(PatchTaskStateBody {
            state: "done".into(),
            actor: "owner".into(),
            reason: Some("terminal event ordering proof".into()),
            ..Default::default()
        }),
    )
    .await
    .expect("terminal settlement and its evidence must commit atomically");

    assert_eq!(closed.0["task"]["state"], "done");
    let persisted: (String, i64, i64) = sqlx::query_as(
        r#"SELECT task.state,task.next_event_seq,count(event.id)
           FROM tasks task
           LEFT JOIN task_events event
             ON event.company_id=task.company_id
            AND event.task_id=task.id
            AND event.event_type='state_change'
           WHERE task.company_id=$1 AND task.id=$2
           GROUP BY task.state,task.next_event_seq"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(persisted, ("done".into(), 1, 1));
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn projection_state_patch_is_snapshot_cas_revisioned_and_atomic(pool: PgPool) {
    let (company_id, task_id) = test_company_and_task(&pool, "projection-state-cas").await;
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-projection-state-cas"),
        Some(pool.clone()),
    );
    let headers = owner_headers(&pool, company_id, "owner").await;
    let stale = patch_task_state(
        State(state.clone()),
        Path(task_id),
        headers.clone(),
        Json(PatchTaskStateBody {
            state: "blocked".into(),
            actor: "owner".into(),
            expected_state: Some("waiting_admin".into()),
            expected_version: Some(1),
            reason: Some("stale projection".into()),
            source_revision: Some("git:stale;bead:stale".into()),
            source_channel_id: None,
            source_message_id: None,
            webauthn_ceremony_id: None,
            webauthn_response: None,
        }),
    )
    .await
    .expect_err("stale snapshot must not mutate task state");
    assert_eq!(stale.0, StatusCode::CONFLICT);
    assert_eq!(stale.1 .0["code"], "task_state_snapshot_stale");
    assert_eq!(stale.1 .0["current_version"], 1);

    let revision = "git:0123456789abcdef0123456789abcdef01234567;bead:2026-07-30T12:00:00Z";
    let fresh = patch_task_state(
        State(state.clone()),
        Path(task_id),
        headers.clone(),
        Json(PatchTaskStateBody {
            state: "blocked".into(),
            actor: "owner".into(),
            expected_state: Some("open".into()),
            expected_version: Some(1),
            reason: Some("canonical full-snapshot projection".into()),
            source_revision: Some(revision.into()),
            source_channel_id: None,
            source_message_id: None,
            webauthn_ceremony_id: None,
            webauthn_response: None,
        }),
    )
    .await
    .expect("fresh projection transition");
    assert_eq!(fresh.0["aggregate_version"], 2);

    let stale_version = patch_task_state(
        State(state.clone()),
        Path(task_id),
        headers.clone(),
        Json(PatchTaskStateBody {
            state: "cancelled".into(),
            actor: "owner".into(),
            expected_version: Some(1),
            ..Default::default()
        }),
    )
    .await
    .expect_err("a stale event-log version must not mutate task state");
    assert_eq!(stale_version.0, StatusCode::CONFLICT);
    assert_eq!(stale_version.1 .0["code"], "task_state_version_stale");
    assert_eq!(stale_version.1 .0["current_version"], 2);

    let receipt_payload: SqlxJson<Value> = sqlx::query_scalar(
        r#"SELECT payload FROM governance_events
           WHERE company_id=$1 AND subject_id=$2 AND action='task_state_changed'
           ORDER BY created_at DESC LIMIT 1"#,
    )
    .bind(company_id)
    .bind(task_id.to_string())
    .fetch_one(&pool)
    .await
    .expect("projection receipt");
    let event_payload: SqlxJson<Value> = sqlx::query_scalar(
        r#"SELECT payload FROM task_events
           WHERE company_id=$1 AND task_id=$2 AND event_type='state_change'
           ORDER BY seq DESC LIMIT 1"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("projection task event");
    for payload in [&receipt_payload.0, &event_payload.0] {
        assert_eq!(payload["from"], "open");
        assert_eq!(payload["to"], "blocked");
        assert_eq!(payload["source_revision"], revision);
    }

    sqlx::raw_sql(
        r#"CREATE FUNCTION fail_projection_state_event() RETURNS trigger LANGUAGE plpgsql AS $$
           BEGIN
               RAISE EXCEPTION 'forced projection state event failure';
           END
           $$;
           CREATE TRIGGER fail_projection_state_event
               BEFORE INSERT ON task_events
               FOR EACH ROW EXECUTE FUNCTION fail_projection_state_event();"#,
    )
    .execute(&pool)
    .await
    .expect("install failing task-event trigger");
    let failed = patch_task_state(
        State(state),
        Path(task_id),
        headers,
        Json(PatchTaskStateBody {
            state: "cancelled".into(),
            actor: "owner".into(),
            expected_state: Some("blocked".into()),
            expected_version: None,
            reason: Some("must roll back".into()),
            source_revision: Some("git:rollback;bead:rollback".into()),
            source_channel_id: None,
            source_message_id: None,
            webauthn_ceremony_id: None,
            webauthn_response: None,
        }),
    )
    .await
    .expect_err("event failure must abort the whole transition");
    assert_eq!(failed.0, StatusCode::INTERNAL_SERVER_ERROR);

    let persisted_state: String = sqlx::query_scalar("SELECT state FROM tasks WHERE id=$1")
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("load task after rollback");
    let receipt_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM governance_events WHERE company_id=$1 AND subject_id=$2 AND action='task_state_changed'",
    )
    .bind(company_id)
    .bind(task_id.to_string())
    .fetch_one(&pool)
    .await
    .expect("count transition receipts");
    assert_eq!(persisted_state, "blocked");
    assert_eq!(receipt_count, 1, "failed transition receipt must roll back");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn exact_terminal_state_patch_replays_without_duplicate_evidence(pool: PgPool) {
    let (company_id, task_id) = test_company_and_task(&pool, "task-terminal-replay").await;
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-task-terminal-replay"),
        Some(pool.clone()),
    );
    let headers = owner_headers(&pool, company_id, "owner").await;
    let request = || PatchTaskStateBody {
        state: "done".into(),
        actor: "owner".into(),
        ..Default::default()
    };
    let first = patch_task_state(
        State(state.clone()),
        Path(task_id),
        headers.clone(),
        Json(request()),
    )
    .await
    .unwrap();
    assert_eq!(first.0["idempotent"], false);
    let replay = patch_task_state(
        State(state.clone()),
        Path(task_id),
        headers.clone(),
        Json(request()),
    )
    .await
    .unwrap();
    assert_eq!(replay.0["idempotent"], true);
    let receipts: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM governance_events WHERE company_id=$1 AND subject_id=$2 AND action='task_state_changed'",
    )
    .bind(company_id)
    .bind(task_id.to_string())
    .fetch_one(&pool)
    .await
    .unwrap();
    let events: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM task_events WHERE company_id=$1 AND task_id=$2 AND event_type='state_change'",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!((receipts, events), (1, 1));

    let conflict = patch_task_state(
        State(state),
        Path(task_id),
        headers,
        Json(PatchTaskStateBody {
            state: "closed".into(),
            actor: "owner".into(),
            ..Default::default()
        }),
    )
    .await
    .unwrap_err();
    assert_eq!(conflict.0, StatusCode::CONFLICT);
    assert_eq!(conflict.1 .0["current_state"], "done");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn linked_direct_terminal_refuses_and_named_break_glass_is_receipted(pool: PgPool) {
    let (company_id, task_id) =
        test_company_and_task(&pool, "task-linked-terminal-break-glass").await;
    crate::company_os::bead_correlation::link_bead_to_task(
        &pool,
        company_id,
        "hsm-task-linked-terminal-break-glass",
        task_id,
        "test",
        "owner",
    )
    .await
    .unwrap();
    let headers = owner_headers(&pool, company_id, "owner").await;
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-task-linked-terminal-break-glass"),
        Some(pool.clone()),
    );

    let refused = patch_task_state(
        State(state.clone()),
        Path(task_id),
        headers.clone(),
        Json(PatchTaskStateBody {
            state: "done".into(),
            actor: "owner".into(),
            ..Default::default()
        }),
    )
    .await
    .unwrap_err();
    assert_eq!(refused.0, StatusCode::CONFLICT);
    assert_eq!(refused.1 .0["code"], "external_close_unsettled");

    let run_id: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,task_id,status,external_system) VALUES($1,$2,'settlement_pending','test') RETURNING id",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        "UPDATE tasks SET state='close_pending',terminal_run_id=$2 WHERE company_id=$1 AND id=$3",
    )
    .bind(company_id)
    .bind(run_id)
    .bind(task_id)
    .execute(&pool)
    .await
    .unwrap();

    let request = || TerminalBreakGlassBody {
        state: "done".into(),
        reason: "owner accepts the explicit external-close inconsistency".into(),
        idempotency_key: "linked-terminal-break-glass-1".into(),
        expected_run_id: run_id,
        actor: "owner".into(),
    };
    let created = post_task_terminal_break_glass(
        State(state.clone()),
        Path(task_id),
        headers.clone(),
        Json(request()),
    )
    .await
    .unwrap();
    assert_eq!(created.0, StatusCode::CREATED);
    assert_eq!(created.1["state"], "done");
    assert_eq!(created.1["created"], true);

    let replay =
        post_task_terminal_break_glass(State(state), Path(task_id), headers, Json(request()))
            .await
            .unwrap();
    assert_eq!(replay.0, StatusCode::OK);
    assert_eq!(replay.1["created"], false);
    let receipts: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM governance_events WHERE company_id=$1 AND subject_id=$2 AND action='authored_linked_terminal_break_glass' AND severity='warn'",
    )
    .bind(company_id)
    .bind(task_id.to_string())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(receipts, 1);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn task_creation_rejects_cross_company_parent(pool: PgPool) {
    let (company_id, _) = test_company_and_task(&pool, "task-parent-local").await;
    let (_, foreign_task_id) = test_company_and_task(&pool, "task-parent-foreign").await;
    let governed = governed_task_headers(&pool, company_id, "operator").await;
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-task-parent-scope"),
        Some(pool),
    );
    let result = create_task(
        State(state),
        Path(company_id),
        governed.clone(),
        Json(CreateTaskBody {
            title: "child".into(),
            specification: None,
            workspace_attachment_paths: None,
            capability_refs: None,
            source: None,
            source_ref: None,
            intent: None,
            project_hint: None,
            customer_hint: None,
            evidence_refs: None,
            dedupe_keys: None,
            tags: None,
            primary_goal_id: None,
            project_id: None,
            owner_persona: None,
            actor: None,
            checked_out_by: None,
            parent_task_id: Some(foreign_task_id),
            execution_task_id: None,
            spawned_by_rule_id: None,
            blocked_by_task_id: None,
            due_at: None,
            priority: None,
            task_type_key: None,
        }),
    )
    .await;
    assert_eq!(result.unwrap_err().0, StatusCode::BAD_REQUEST);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn free_text_reviewer_cannot_review_handoff(pool: PgPool) {
    let (company_id, task_id) = test_company_and_task(&pool, "handoff-auth").await;
    let handoff_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO task_handoffs
           (company_id, task_id, from_agent, to_agent, handoff_contract, review_contract)
           VALUES ($1,$2,'worker-a','worker-b','{}','{}') RETURNING id"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-handoff-auth"),
        Some(pool),
    );
    let result = review_task_handoff(
        State(state),
        Path(handoff_id),
        HeaderMap::new(),
        Json(ReviewTaskHandoffBody {
            decision: "accept".into(),
            reviewer: "made-up-reviewer".into(),
            notes: String::new(),
        }),
    )
    .await;
    assert_eq!(result.unwrap_err().0, StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn authenticated_non_recipient_cannot_review_handoff(pool: PgPool) {
    let (company_id, task_id) = test_company_and_task(&pool, "handoff-recipient-authority").await;
    let principal_id = sqlx::query_scalar::<_, Uuid>("INSERT INTO agent_bindings (company_id,label,runtime_kind) VALUES ($1,'stranger','test') RETURNING id")
        .bind(company_id).fetch_one(&pool).await.unwrap();
    let token = "hsm_principal_handoff_stranger_test";
    sqlx::query("INSERT INTO company_principal_tokens (company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES ($1,'stranger',$2,'test','agent_binding',$3)")
        .bind(company_id)
        .bind(super::super::work_package_governance::hash_principal_token(token))
        .bind(principal_id)
        .execute(&pool).await.unwrap();
    let handoff_id = sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO task_handoffs (company_id,task_id,from_agent,to_agent) VALUES ($1,$2,'worker-a','worker-b') RETURNING id",
    ).bind(company_id).bind(task_id).fetch_one(&pool).await.unwrap();
    let mut headers = HeaderMap::new();
    headers.insert(
        super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
        token.parse().unwrap(),
    );
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-handoff-recipient-authority"),
        Some(pool),
    );
    let result = review_task_handoff(
        State(state),
        Path(handoff_id),
        headers,
        Json(ReviewTaskHandoffBody {
            decision: "accept".into(),
            reviewer: "stranger".into(),
            notes: String::new(),
        }),
    )
    .await;
    assert_eq!(result.unwrap_err().0, StatusCode::FORBIDDEN);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn handoff_review_obeys_tasks_delegation_policy(pool: PgPool) {
    let (company_id, task_id) = test_company_and_task(&pool, "handoff-review-delegation").await;
    sqlx::query("UPDATE companies SET metadata=jsonb_set(metadata,'{work_package_policy}',COALESCE(metadata->'work_package_policy','{}'::jsonb) || jsonb_build_object('enforce_delegation',true),true) WHERE id=$1")
        .bind(company_id).execute(&pool).await.unwrap();
    let owner_id: Uuid = sqlx::query_scalar("INSERT INTO company_agents (company_id,name,role) VALUES ($1,'owner','owner') RETURNING id")
        .bind(company_id).fetch_one(&pool).await.unwrap();
    let recipient_id: Uuid = sqlx::query_scalar("INSERT INTO company_agents (company_id,name,role) VALUES ($1,'recipient','worker') RETURNING id")
        .bind(company_id).fetch_one(&pool).await.unwrap();
    let token = "hsmp_handoff_review_delegation_token";
    sqlx::query("INSERT INTO company_principal_tokens (company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES ($1,'recipient',$2,'owner','company_agent',$3)")
        .bind(company_id).bind(super::super::work_package_governance::hash_principal_token(token)).bind(recipient_id).execute(&pool).await.unwrap();
    let handoff_id: Uuid = sqlx::query_scalar("INSERT INTO task_handoffs (company_id,task_id,from_agent,to_agent) VALUES ($1,$2,'sender','recipient') RETURNING id")
        .bind(company_id).bind(task_id).fetch_one(&pool).await.unwrap();
    let mut headers = HeaderMap::new();
    headers.insert(
        super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
        token.parse().unwrap(),
    );
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-handoff-review-delegation"),
        Some(pool.clone()),
    );
    let review = || ReviewTaskHandoffBody {
        decision: "accept".into(),
        reviewer: "recipient".into(),
        notes: String::new(),
    };
    let denied = review_task_handoff(
        State(state.clone()),
        Path(handoff_id),
        headers.clone(),
        Json(review()),
    )
    .await;
    assert_eq!(denied.unwrap_err().0, StatusCode::FORBIDDEN);
    sqlx::query("INSERT INTO company_delegations (company_id,grantor,grantee,action_scope,expires_at,grantor_kind,grantor_id,grantee_kind,grantee_id) VALUES ($1,'owner','recipient',$2,now()+interval '1 hour','company_agent',$3,'company_agent',$4)")
        .bind(company_id).bind(TASK_MUTATION_SCOPE).bind(owner_id).bind(recipient_id).execute(&pool).await.unwrap();
    let _ = review_task_handoff(State(state), Path(handoff_id), headers, Json(review()))
        .await
        .unwrap();
    let payload: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT payload FROM governance_events WHERE company_id=$1 AND action='handoff_review'",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(payload.0["governance"]["scope"], TASK_MUTATION_SCOPE);
    assert_eq!(payload.0["governance"]["delegation"]["mode"], "delegated");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn spawn_rule_redacts_contracts_before_storage_and_projection(pool: PgPool) {
    let company_id = sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO companies (slug, display_name) VALUES ('spawn-redaction','Spawn Redaction') RETURNING id",
    ).fetch_one(&pool).await.unwrap();
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-spawn-redaction"),
        Some(pool.clone()),
    );
    let governed = governed_task_headers(&pool, company_id, "operator").await;
    let operator_id: Uuid =
        sqlx::query_scalar("SELECT id FROM company_agents WHERE company_id=$1 AND name='operator'")
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    delegate_assignment_scope(&pool, company_id, "operator", operator_id).await;
    let secret = "sk_live_spawn_rule_secret_123456789";
    let created = create_spawn_rule(
        State(state.clone()),
        Path(company_id),
        governed.clone(),
        Json(CreateSpawnRuleBody {
            trigger_state: "open".into(),
            title_pattern: Some(format!("launch {secret}")),
            owner_persona: Some("operator".into()),
            max_subtasks: 2,
            subagent_persona: "worker".into(),
            handoff_contract: json!({"api_key":secret}),
            review_contract: json!({"evidence":format!("Bearer {secret}")}),
        }),
    )
    .await
    .expect("spawn rule created")
    .1
     .0;
    assert!(!created.to_string().contains(secret));
    let stored: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT jsonb_build_object('handoff',handoff_contract,'review',review_contract,'title',title_pattern) FROM task_spawn_rules WHERE company_id=$1",
    ).bind(company_id).fetch_one(&pool).await.unwrap();
    assert!(!stored.0.to_string().contains(secret));
    let listed = list_spawn_rules(State(state), Path(company_id))
        .await
        .unwrap()
        .0;
    assert!(!listed.to_string().contains(secret));
}

async fn install_slow_task_update_trigger(pool: &PgPool) {
    sqlx::query(
        r#"CREATE OR REPLACE FUNCTION test_slow_task_update() RETURNS trigger AS $$
           BEGIN
             PERFORM pg_sleep(0.2);
             RETURN NEW;
           END;
           $$ LANGUAGE plpgsql"#,
    )
    .execute(pool)
    .await
    .expect("install slow task update function");
    sqlx::query(
        r#"CREATE TRIGGER test_slow_task_update_trigger
           BEFORE UPDATE ON tasks
           FOR EACH ROW EXECUTE FUNCTION test_slow_task_update()"#,
    )
    .execute(pool)
    .await
    .expect("install slow task update trigger");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn concurrent_stigmergic_notes_preserve_both_accepted_writes(pool: PgPool) {
    let (company_id, task_id) = test_company_and_task(&pool, "task-note-concurrency").await;
    install_slow_task_update_trigger(&pool).await;
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-task-note-concurrency"),
        Some(pool.clone()),
    );
    let governed = governed_task_headers(&pool, company_id, "operator").await;
    let first = post_task_stigmergic_note(
        State(state.clone()),
        Path(task_id),
        governed.clone(),
        Json(PostStigmergicNoteBody {
            text: "first concurrent note".into(),
            actor: "operator".into(),
            meta: None,
        }),
    );
    let second = post_task_stigmergic_note(
        State(state),
        Path(task_id),
        governed.clone(),
        Json(PostStigmergicNoteBody {
            text: "second concurrent note".into(),
            actor: "operator".into(),
            meta: None,
        }),
    );
    let (first, second) = tokio::join!(first, second);
    let _ = first.expect("first note accepted");
    let _ = second.expect("second note accepted");

    let notes: SqlxJson<Value> = sqlx::query_scalar("SELECT context_notes FROM tasks WHERE id=$1")
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("stored notes");
    let rendered = notes.0.to_string();
    assert!(rendered.contains("first concurrent note"), "{rendered}");
    assert!(rendered.contains("second concurrent note"), "{rendered}");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn concurrent_blocker_updates_cannot_jointly_create_a_cycle(pool: PgPool) {
    let (company_id, task_a) = test_company_and_task(&pool, "task-blocker-concurrency").await;
    let task_b: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,display_number) VALUES($1,'task b',2) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    install_slow_task_update_trigger(&pool).await;
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-task-blocker-concurrency"),
        Some(pool.clone()),
    );
    let governed = governed_task_headers(&pool, company_id, "operator").await;
    let a_on_b = patch_task_blocker(
        State(state.clone()),
        Path(task_a),
        governed.clone(),
        Json(PatchTaskBlockerBody {
            blocked_by_task_id: Some(task_b),
            actor: "operator".into(),
        }),
    );
    let b_on_a = patch_task_blocker(
        State(state),
        Path(task_b),
        governed.clone(),
        Json(PatchTaskBlockerBody {
            blocked_by_task_id: Some(task_a),
            actor: "operator".into(),
        }),
    );
    let (a_result, b_result) = tokio::join!(a_on_b, b_on_a);
    let successes = usize::from(a_result.is_ok()) + usize::from(b_result.is_ok());
    assert_eq!(successes, 1, "exactly one edge may commit");
    let rejected = a_result.err().or_else(|| b_result.err()).unwrap();
    assert_eq!(rejected.0, StatusCode::BAD_REQUEST);

    let creates_cycle: bool = sqlx::query_scalar(
        r#"SELECT EXISTS(
             SELECT 1 FROM tasks a JOIN tasks b ON a.blocked_by_task_id=b.id
             WHERE a.id=$1 AND b.blocked_by_task_id=a.id
           )"#,
    )
    .bind(task_a)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(!creates_cycle);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn stigmergic_event_never_persists_an_unknown_prefix_secret(pool: PgPool) {
    let (company_id, task_id) = test_company_and_task(&pool, "task-note-event-redaction").await;
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-task-note-event-redaction"),
        Some(pool.clone()),
    );
    let governed = governed_task_headers(&pool, company_id, "operator").await;
    let secret = "aB3dE9fG2hJ8kL4mN7pQ1rS5tU0vW6xY";
    let _ = post_task_stigmergic_note(
        State(state),
        Path(task_id),
        governed.clone(),
        Json(PostStigmergicNoteBody {
            text: format!("credential observed: {secret}"),
            actor: "operator".into(),
            meta: None,
        }),
    )
    .await
    .expect("note accepted");

    let payload: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT payload FROM task_events WHERE task_id=$1 AND event_type='stigmergic_note' ORDER BY created_at DESC LIMIT 1",
    )
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("stigmergic task event");
    assert!(
        !payload.0.to_string().contains(secret),
        "secret leaked: {}",
        payload.0
    );
}

async fn seed_pending_recovery_execution(pool: &PgPool, slug: &str) -> (Uuid, Uuid, Uuid) {
    let (company_id, failed_task_id) = test_company_and_task(pool, slug).await;
    let proposal_task_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO tasks(
               company_id,title,state,display_number,parent_task_id,requires_human,capability_refs
           ) VALUES(
               $1,'Recovery proposal','in_progress',2,$2,false,
               '[{"kind":"replanner","ref":"replan_proposal","role":"advisory"}]'::jsonb
           ) RETURNING id"#,
    )
    .bind(company_id)
    .bind(failed_task_id)
    .fetch_one(pool)
    .await
    .expect("seed recovery proposal");
    let approval = super::super::execution_log::append(
        pool,
        proposal_task_id,
        company_id,
        "recovery_proposal_approved",
        "owner",
        json!({
            "failed_task_id":failed_task_id,
            "proposal_task_id":proposal_task_id,
            "recovery":"retry",
        }),
    )
    .await
    .expect("seed recovery approval");
    let execution_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_recovery_execution_outbox(
               company_id,proposal_task_id,failed_task_id,action,approval_event_seq
           ) VALUES($1,$2,$3,'retry',$4) RETURNING id"#,
    )
    .bind(company_id)
    .bind(proposal_task_id)
    .bind(failed_task_id)
    .bind(approval.seq)
    .fetch_one(pool)
    .await
    .expect("seed recovery execution");
    (company_id, proposal_task_id, execution_id)
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn recovery_execution_reads_are_bounded_stable_and_tenant_scoped(pool: PgPool) {
    let (company_id, proposal_task_id, execution_id) =
        seed_pending_recovery_execution(&pool, "recovery-read-owner").await;
    let (other_company_id, _, other_execution_id) =
        seed_pending_recovery_execution(&pool, "recovery-read-other").await;
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-recovery-read"),
        Some(pool),
    );

    let page = list_recovery_executions(
        State(state.clone()),
        Path(company_id),
        Query(ListRecoveryExecutionsQuery {
            status: Some("pending".into()),
            proposal_task_id: Some(proposal_task_id),
            limit: Some(1),
            offset: Some(0),
        }),
    )
    .await
    .expect("owner recovery page")
    .0;
    assert_eq!(page["company_id"], company_id.to_string());
    assert_eq!(page["executions"].as_array().map(Vec::len), Some(1));
    assert_eq!(page["executions"][0]["id"], execution_id.to_string());
    assert_eq!(page["executions"][0]["status"], "pending");
    assert_eq!(page["executions"][0]["attempt_count"], 0);

    let foreign_page = list_recovery_executions(
        State(state),
        Path(other_company_id),
        Query(ListRecoveryExecutionsQuery {
            status: None,
            proposal_task_id: Some(proposal_task_id),
            limit: Some(10),
            offset: Some(0),
        }),
    )
    .await
    .expect("foreign filter is an empty page")
    .0;
    assert_eq!(foreign_page["executions"].as_array().map(Vec::len), Some(0));
    assert_ne!(execution_id, other_execution_id);
}
// ── Org-chart bounded assignment ────────────────────────────────────────

/// exec -> cos -> mgr -> builder, plus a sibling branch cos -> other_mgr.
/// Returns the company and the agent names, already wired into the chart.
async fn assignment_chart(pool: &PgPool, slug: &str) -> Uuid {
    let company_id = sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO companies (slug, display_name) VALUES ($1,$1) RETURNING id",
    )
    .bind(slug)
    .fetch_one(pool)
    .await
    .unwrap();
    let mut last: Option<Uuid> = None;
    let mut cos = None;
    for (name, role, chain) in [
        ("exec", "owner", true),
        ("cos", "Chief of Staff", true),
        ("mgr", "Engineering Lead", true),
        ("builder", "worker", true),
    ] {
        let id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO company_agents(company_id,name,role,status,reports_to) \
             VALUES($1,$2,$3,'active',$4) RETURNING id",
        )
        .bind(company_id)
        .bind(name)
        .bind(role)
        .bind(if chain { last } else { None })
        .fetch_one(pool)
        .await
        .unwrap();
        if name == "cos" {
            cos = Some(id);
        }
        last = Some(id);
    }
    // Sibling branch, so "sideways" is a real direction and not just "unrelated".
    sqlx::query(
        "INSERT INTO company_agents(company_id,name,role,status,reports_to) \
         VALUES($1,'other-mgr','Research Lead','active',$2)",
    )
    .bind(company_id)
    .bind(cos.unwrap())
    .execute(pool)
    .await
    .unwrap();
    company_id
}

async fn may_direct(pool: &PgPool, company_id: Uuid, actor: &str, target: &str) -> bool {
    let mut tx = pool.begin().await.unwrap();
    let verdict = enforce_assignment_within_subtree_tx(
        &mut tx,
        company_id,
        actor,
        Some(target),
        "owner_persona",
    )
    .await
    .is_ok();
    tx.rollback().await.unwrap();
    verdict
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn work_travels_down_the_chart_but_never_up_or_sideways(pool: PgPool) {
    let company_id = assignment_chart(&pool, "assign-direction").await;

    // Down, at one hop and at several.
    assert!(may_direct(&pool, company_id, "mgr", "builder").await);
    assert!(may_direct(&pool, company_id, "cos", "builder").await);
    assert!(may_direct(&pool, company_id, "exec", "builder").await);
    // At yourself.
    assert!(may_direct(&pool, company_id, "builder", "builder").await);

    // Up — the defect this whole change set exists to close.
    assert!(
        !may_direct(&pool, company_id, "builder", "mgr").await,
        "a builder must not be able to put work on its own manager"
    );
    assert!(!may_direct(&pool, company_id, "mgr", "exec").await);

    // Sideways, into a sibling branch under the same CoS.
    assert!(!may_direct(&pool, company_id, "mgr", "other-mgr").await);

    // An actor that is not in the chart at all keeps its old behaviour: it is
    // bounded by delegation scope, not by a subtree it does not occupy.
    assert!(may_direct(&pool, company_id, "some-runtime-binding", "builder").await);
    assert!(may_direct(&pool, company_id, "mgr", "not-an-agent").await);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn create_task_refuses_an_owner_persona_above_the_caller(pool: PgPool) {
    // Proves the guard is actually wired into the handler, not merely present.
    let company_id = assignment_chart(&pool, "assign-create-task").await;
    let token = "hsmp_assignment_builder_token";
    let builder_id: Uuid =
        sqlx::query_scalar("SELECT id FROM company_agents WHERE company_id=$1 AND name='builder'")
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    sqlx::query(
        "INSERT INTO company_principal_tokens \
           (company_id,principal,token_hash,created_by,principal_kind,principal_id) \
         VALUES ($1,'builder',$2,'exec','company_agent',$3)",
    )
    .bind(company_id)
    .bind(super::super::work_package_governance::hash_principal_token(
        token,
    ))
    .bind(builder_id)
    .execute(&pool)
    .await
    .unwrap();

    // Give the builder real, unimpeachable task authority — a root grant from the
    // company owner. This is the point of the test: delegation scope and position
    // in the chart are orthogonal. Holding `company_os:tasks` says the builder may
    // mutate tasks; it says nothing about whom it may put them on. Without this the
    // request dies at the delegation gate and never reaches the subtree check,
    // which would make the test pass for the wrong reason.
    let exec_id: Uuid =
        sqlx::query_scalar("SELECT id FROM company_agents WHERE company_id=$1 AND name='exec'")
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    sqlx::query(
        "INSERT INTO company_delegations \
           (company_id,grantor,grantee,action_scope,status,expires_at, \
            grantor_kind,grantor_id,grantee_kind,grantee_id) \
         VALUES ($1,'exec','builder',$2,'active', now() + interval '7 days', \
                 'company_agent',$3,'company_agent',$4)",
    )
    .bind(company_id)
    .bind(TASK_MUTATION_SCOPE)
    .bind(exec_id)
    .bind(builder_id)
    .execute(&pool)
    .await
    .unwrap();
    // This test is specifically about the org-chart boundary. Give the
    // builder the separate assignment grant so an upward request reaches that
    // boundary instead of being refused earlier for its missing scope.
    delegate_assignment_scope(&pool, company_id, "builder", builder_id).await;

    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-assignment-direction"),
        Some(pool.clone()),
    );
    let mut headers = HeaderMap::new();
    headers.insert(
        super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
        token.parse().unwrap(),
    );

    let upward: CreateTaskBody = serde_json::from_value(json!({
        "title": "work for my manager",
        "actor": "builder",
        "owner_persona": "mgr",
    }))
    .unwrap();
    let refusal = create_task(
        State(state.clone()),
        Path(company_id),
        headers.clone(),
        Json(upward),
    )
    .await
    .expect_err("a builder must not open a task owned by its manager");
    assert_eq!(refusal.0, StatusCode::FORBIDDEN, "body: {}", refusal.1 .0);
    assert_eq!(
        refusal.1 .0["field"], "owner_persona",
        "body: {}",
        refusal.1 .0
    );

    let downward: CreateTaskBody = serde_json::from_value(json!({
        "title": "work for myself",
        "actor": "builder",
        "owner_persona": "builder",
    }))
    .unwrap();
    let _ = create_task(State(state), Path(company_id), headers, Json(downward))
        .await
        .expect("but it may still own its own work");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn create_task_refuses_a_checked_out_by_above_the_caller(pool: PgPool) {
    // Same setup as the owner_persona case: the builder holds real task and
    // assignment authority, so only the org-chart fence can refuse the request.
    let company_id = assignment_chart(&pool, "assign-create-checkout").await;
    let token = "hsmp_assignment_checkout_builder_token";
    let builder_id: Uuid =
        sqlx::query_scalar("SELECT id FROM company_agents WHERE company_id=$1 AND name='builder'")
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    let exec_id: Uuid =
        sqlx::query_scalar("SELECT id FROM company_agents WHERE company_id=$1 AND name='exec'")
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    sqlx::query(
        "INSERT INTO company_principal_tokens \
           (company_id,principal,token_hash,created_by,principal_kind,principal_id) \
         VALUES ($1,'builder',$2,'exec','company_agent',$3)",
    )
    .bind(company_id)
    .bind(super::super::work_package_governance::hash_principal_token(
        token,
    ))
    .bind(builder_id)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO company_delegations \
           (company_id,grantor,grantee,action_scope,status,expires_at, \
            grantor_kind,grantor_id,grantee_kind,grantee_id) \
         VALUES ($1,'exec','builder',$2,'active', now() + interval '7 days', \
                 'company_agent',$3,'company_agent',$4)",
    )
    .bind(company_id)
    .bind(TASK_MUTATION_SCOPE)
    .bind(exec_id)
    .bind(builder_id)
    .execute(&pool)
    .await
    .unwrap();
    delegate_assignment_scope(&pool, company_id, "builder", builder_id).await;

    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-assignment-checkout-direction"),
        Some(pool.clone()),
    );
    let mut headers = HeaderMap::new();
    headers.insert(
        super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
        token.parse().unwrap(),
    );

    let upward: CreateTaskBody = serde_json::from_value(json!({
        "title": "check this out to my manager",
        "actor": "builder",
        "checked_out_by": "mgr",
    }))
    .unwrap();
    let refusal = create_task(
        State(state.clone()),
        Path(company_id),
        headers.clone(),
        Json(upward),
    )
    .await
    .expect_err("a builder must not open a task checked out to its manager");
    assert_eq!(refusal.0, StatusCode::FORBIDDEN, "body: {}", refusal.1 .0);
    assert_eq!(
        refusal.1 .0["field"], "checked_out_by",
        "body: {}",
        refusal.1 .0
    );
    let upward_tasks: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM tasks WHERE company_id=$1 AND checked_out_by='mgr'",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        upward_tasks, 0,
        "a refused create must not persist the task"
    );

    let own: CreateTaskBody = serde_json::from_value(json!({
        "title": "checked out to myself",
        "actor": "builder",
        "checked_out_by": "builder",
    }))
    .unwrap();
    let _ = create_task(State(state), Path(company_id), headers, Json(own))
        .await
        .expect("but it may still check work out to itself");
}
