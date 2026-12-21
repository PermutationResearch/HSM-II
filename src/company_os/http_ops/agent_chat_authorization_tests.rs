use super::*;
use axum::body::Body;
use axum::http::Request;
use sqlx::PgPool;
use tower::ServiceExt;

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn agent_chat_requires_verified_principal_before_thread_or_tool_access(pool: PgPool) {
    let _env = crate::company_os::tool_cycle_journal::credential_env_lock_for_tests().await;
    const TRANSPORT_BEARER: &str = "agent-chat-auth-transport-bearer";
    std::env::set_var("HSM_COMPANY_API_BEARER_TOKEN", TRANSPORT_BEARER);
    std::env::remove_var("HSM_COMPANY_API_ALLOW_NO_AUTH");
    let company_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO companies (slug,display_name,metadata)
           VALUES ('agent-chat-auth','agent-chat-auth',
             jsonb_build_object('work_package_policy',jsonb_build_object(
               'require_principal_token',true,'enforce_delegation',true)))
           RETURNING id"#,
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-agent-chat-auth"),
        Some(pool.clone()),
    );
    // `/agent-chat` is registered by `http_companies::router`, not by this
    // module's. Against `http_ops::router()` the request 404s before it can
    // reach any authorization code, so the 401 this test exists to prove
    // was never actually exercised.
    //
    // The handler also takes `Extension<VerifiedMutationAdmission>`, which
    // only `require_company_mutation_admission` supplies; without it axum
    // answers 500 for a missing extension. Layer the real middleware rather
    // than injecting an admission by hand: this test is specifically about
    // an *unauthenticated* caller, and the middleware refusing before the
    // handler runs is exactly the behaviour under test. It is viable here
    // because this module already pins `HSM_COMPANY_API_BEARER_TOKEN`, so
    // the transport check passes and the 401 comes from the principal
    // check, not from the transport gate.
    let response = super::super::http_companies::router()
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            require_company_mutation_admission,
        ))
        .with_state(state.clone())
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/company/companies/{company_id}/agent-chat"))
                .header("authorization", format!("Bearer {TRANSPORT_BEARER}"))
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({"message":"create a task","actor":"forged-owner"}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    let thread_count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM chat_threads WHERE company_id=$1")
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        thread_count, 0,
        "authorization must precede thread mutation"
    );

    let owner_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'owner','owner','active') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let worker_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'chat-worker','worker','active') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let token = "hsmp_agent_chat_scope_test_token";
    sqlx::query(
        r#"INSERT INTO company_principal_tokens
           (company_id,principal,token_hash,created_by,principal_kind,principal_id)
           VALUES($1,'chat-worker',$2,'owner','company_agent',$3)"#,
    )
    .bind(company_id)
    .bind(super::super::work_package_governance::hash_principal_token(
        token,
    ))
    .bind(worker_id)
    .execute(&pool)
    .await
    .unwrap();
    let delegation_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_delegations
           (company_id,grantor,grantee,action_scope,expires_at,grantor_kind,grantor_id,grantee_kind,grantee_id)
           VALUES($1,'owner','chat-worker','company_os:memory',now()+interval '1 hour',
                  'company_agent',$2,'company_agent',$3) RETURNING id"#,
    )
    .bind(company_id)
    .bind(owner_id)
    .bind(worker_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let foreign_company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('agent-chat-auth-foreign','foreign') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let foreign_thread_id: Uuid = sqlx::query_scalar(
        "INSERT INTO chat_threads(company_id,actor) VALUES($1,'foreign') RETURNING id",
    )
    .bind(foreign_company_id)
    .fetch_one(&pool)
    .await
    .unwrap();

    async fn chat_status(
        state: ConsoleState,
        company_id: Uuid,
        thread_id: Uuid,
        token: &str,
    ) -> StatusCode {
        super::super::http_companies::router()
            .layer(axum::middleware::from_fn_with_state(
                state.clone(),
                require_company_mutation_admission,
            ))
            .with_state(state)
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/api/company/companies/{company_id}/agent-chat"))
                    .header("authorization", format!("Bearer {TRANSPORT_BEARER}"))
                    .header("content-type", "application/json")
                    .header(
                        super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                        token,
                    )
                    .body(Body::from(
                        json!({
                            "message":"create a task",
                            "actor":"forged-owner",
                            "thread_id":thread_id,
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap()
            .status()
    }

    assert_eq!(
        chat_status(state.clone(), company_id, foreign_thread_id, token).await,
        StatusCode::FORBIDDEN
    );
    sqlx::query("UPDATE company_delegations SET action_scope=$2 WHERE id=$1")
        .bind(delegation_id)
        .bind(super::super::work_package_governance::SCOPE_TOOLS)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        chat_status(state, company_id, foreign_thread_id, token).await,
        StatusCode::NOT_FOUND
    );
    let admission_actor: String = sqlx::query_scalar(
        "SELECT actor FROM governance_events WHERE company_id=$1 AND action='agent_chat_admitted' ORDER BY created_at DESC LIMIT 1",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(admission_actor, "chat-worker");
    let foreign_messages: i64 =
        sqlx::query_scalar("SELECT count(*) FROM chat_thread_messages WHERE thread_id=$1")
            .bind(foreign_thread_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(foreign_messages, 0);
    std::env::remove_var("HSM_COMPANY_API_BEARER_TOKEN");
}
