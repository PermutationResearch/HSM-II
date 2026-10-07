//! Behavioural proof for the companion-history receipts: each newly appended
//! message mints exactly one `companion_message_appended` governance event in
//! the handler's transaction; an idempotent replay and a read mint none.
use super::*;
use axum::response::IntoResponse;

const OPERATOR: &str = "companion-operator";

struct Fixture {
    pool: PgPool,
    company_id: Uuid,
    companion_id: Uuid,
    headers: HeaderMap,
}

impl Fixture {
    async fn new(pool: PgPool, slug: &str) -> Self {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id",
        )
        .bind(slug)
        .fetch_one(&pool)
        .await
        .expect("seed company");
        let companion_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'companion','member','active') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("seed companion");
        let operator_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,$2,'owner','active') RETURNING id",
        )
        .bind(company_id)
        .bind(OPERATOR)
        .fetch_one(&pool)
        .await
        .expect("seed operator");
        let token = format!("hsmp_companion_receipts_{company_id}");
        sqlx::query(
            r#"INSERT INTO company_principal_tokens
               (company_id,principal,token_hash,created_by,principal_kind,principal_id)
               VALUES($1,$2,$3,'test','company_agent',$4)"#,
        )
        .bind(company_id)
        .bind(OPERATOR)
        .bind(super::super::work_package_governance::hash_principal_token(
            &token,
        ))
        .bind(operator_id)
        .execute(&pool)
        .await
        .expect("seed token");
        let mut headers = HeaderMap::new();
        headers.insert(
            super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            token.parse().expect("token header"),
        );
        Self {
            pool,
            company_id,
            companion_id,
            headers,
        }
    }

    async fn call(&self, body: Value) -> (StatusCode, Value) {
        let state = ConsoleState::new(std::env::temp_dir(), Some(self.pool.clone()));
        let body: CompanionHistoryBody = serde_json::from_value(body).expect("request body");
        let response = post_companion_history(
            Path(self.company_id),
            State(state),
            self.headers.clone(),
            Extension(super::super::http_api::VerifiedMutationAdmission {
                company_id: self.company_id,
                actor: OPERATOR.into(),
                platform_authority: false,
            }),
            Json(body),
        )
        .await
        .into_response();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
            .await
            .expect("response body");
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    async fn receipts(&self) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='companion_message_appended'",
        )
        .bind(self.company_id)
        .fetch_one(&self.pool)
        .await
        .expect("count receipts")
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn each_new_companion_message_mints_one_receipt_and_replays_mint_none(pool: PgPool) {
    let f = Fixture::new(pool, "companion-receipts").await;
    let turn = Uuid::new_v4();
    let append_user = json!({
        "operation": "append_user",
        "companion_agent_id": f.companion_id,
        "turn_id": turn,
        "text": "what is due this week?",
        "idempotency_key": "user-1",
    });

    let (status, body) = f.call(append_user.clone()).await;
    assert_eq!(status, StatusCode::OK, "append_user: {body}");
    assert_eq!(
        f.receipts().await,
        1,
        "a new user message mints one receipt"
    );
    let thread_id = body["thread_id"].clone();

    let (status, body) = f.call(append_user).await;
    assert_eq!(status, StatusCode::OK, "replay: {body}");
    assert_eq!(
        f.receipts().await,
        1,
        "an idempotent replay returns the stored message and mints no second receipt"
    );

    let (status, body) = f
        .call(json!({"operation": "load", "companion_agent_id": f.companion_id}))
        .await;
    assert_eq!(status, StatusCode::OK, "load: {body}");
    assert_eq!(
        f.receipts().await,
        1,
        "a load appends nothing and mints nothing"
    );

    let append_assistant = json!({
        "operation": "append_assistant",
        "companion_agent_id": f.companion_id,
        "thread_id": thread_id,
        "turn_id": turn,
        "text": "two invoices and a permit renewal",
        "idempotency_key": "assistant-1",
    });
    let (status, body) = f.call(append_assistant.clone()).await;
    assert_eq!(status, StatusCode::OK, "append_assistant: {body}");
    assert_eq!(
        f.receipts().await,
        2,
        "a new assistant message mints one receipt"
    );
    let (status, _) = f.call(append_assistant).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(f.receipts().await, 2, "an assistant replay mints none");

    let actor: String = sqlx::query_scalar(
        "SELECT actor FROM governance_events WHERE company_id=$1 AND action='companion_message_appended' ORDER BY created_at LIMIT 1",
    )
    .bind(f.company_id)
    .fetch_one(&f.pool)
    .await
    .expect("receipt actor");
    assert_eq!(
        actor, OPERATOR,
        "the receipt names the revalidated principal"
    );
}
