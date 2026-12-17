use super::*;
use axum::body::Body;
use axum::http::{Method, Request};
use sqlx::PgPool;
use tower::ServiceExt;

use crate::company_os::work_package_governance::PRINCIPAL_TOKEN_HEADER;

const VERIFIER: &str = "personal-agent-test-verifier-0123456789-abcdefghij";
const REDIRECT: &str = "https://agent.example/callback?app=1";

struct Fixture {
    state: ConsoleState,
    company_id: Uuid,
    owner_token: String,
    worker_token: String,
    customer_a: Uuid,
    customer_b: Uuid,
}

async fn principal_token(pool: &PgPool, company_id: Uuid, name: &str, role: &str) -> String {
    let agent_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,$2,$3,'active') RETURNING id",
    )
    .bind(company_id)
    .bind(name)
    .bind(role)
    .fetch_one(pool)
    .await
    .unwrap();
    let token = format!("hsmp_customer_agent_{name}_test_token");
    sqlx::query(
        r#"INSERT INTO company_principal_tokens
           (company_id,principal,token_hash,created_by,principal_kind,principal_id,expires_at)
           VALUES($1,$2,$3,'test','company_agent',$4,now()+interval '1 hour')"#,
    )
    .bind(company_id)
    .bind(name)
    .bind(hash_principal_token(&token))
    .bind(agent_id)
    .execute(pool)
    .await
    .unwrap();
    token
}

async fn seed_company(pool: &PgPool, slug: &str) -> Uuid {
    sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
        .bind(slug)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn seed_customer(pool: &PgPool, company_id: Uuid, name: &str) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO company_customers(company_id,name,status) VALUES($1,$2,'active') RETURNING id",
    )
    .bind(company_id)
    .bind(name)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn fixture(pool: PgPool) -> Fixture {
    let company_id = seed_company(&pool, "customer-agent-access").await;
    let owner_token = principal_token(&pool, company_id, "owner", "owner").await;
    let worker_token = principal_token(&pool, company_id, "worker", "worker").await;
    let customer_a = seed_customer(&pool, company_id, "Alice Tenant").await;
    let customer_b = seed_customer(&pool, company_id, "Bob Tenant").await;
    let task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Fix leaking tap','in_progress',1) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    for (customer, title, task, body) in [
        (
            customer_a,
            "Leaking tap in unit 4",
            Some(task_id),
            "internal triage note",
        ),
        (
            customer_a,
            "Hallway light out",
            None,
            "internal triage note",
        ),
        (customer_b, "Bob's broken heater", None, "bob private"),
    ] {
        sqlx::query(
            "INSERT INTO customer_requests(company_id,customer_id,task_id,title,body,request_type) VALUES($1,$2,$3,$4,$5,'support')",
        )
        .bind(company_id)
        .bind(customer)
        .bind(task)
        .bind(title)
        .bind(body)
        .execute(&pool)
        .await
        .unwrap();
    }
    Fixture {
        state: ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-customer-agent-access"),
            Some(pool),
        ),
        company_id,
        owner_token,
        worker_token,
        customer_a,
        customer_b,
    }
}

async fn call(
    state: &ConsoleState,
    method: Method,
    uri: &str,
    headers: &[(&str, &str)],
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut request = Request::builder().method(method).uri(uri);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let request = match body {
        Some(body) => request
            .header("content-type", "application/json")
            .body(Body::from(body.to_string())),
        None => request.body(Body::empty()),
    }
    .unwrap();
    let response = router()
        .with_state(state.clone())
        .oneshot(request)
        .await
        .unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, value)
}

fn base(company_id: Uuid) -> String {
    format!("/api/company/companies/{company_id}/customer-agent")
}

async fn register_client(fx: &Fixture) -> String {
    let (status, body) = call(
        &fx.state,
        Method::POST,
        &format!("{}/admin/clients", base(fx.company_id)),
        &[(PRINCIPAL_TOKEN_HEADER, fx.owner_token.as_str())],
        Some(json!({ "displayName": "Pocket Assistant", "redirectUris": [REDIRECT] })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["client"]["clientId"].as_str().unwrap().to_string()
}

async fn issue_invite(fx: &Fixture, customer_id: Uuid) -> String {
    let (status, body) = call(
        &fx.state,
        Method::POST,
        &format!("{}/admin/invites", base(fx.company_id)),
        &[(PRINCIPAL_TOKEN_HEADER, fx.owner_token.as_str())],
        Some(json!({ "customerId": customer_id })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["code"].as_str().unwrap().to_string()
}

async fn authorize(fx: &Fixture, client_id: &str, invite: &str) -> (StatusCode, Value) {
    call(
        &fx.state,
        Method::POST,
        &format!("{}/oauth/authorize", base(fx.company_id)),
        &[],
        Some(json!({
            "clientId": client_id,
            "redirectUri": REDIRECT,
            "scope": SCOPE_REQUESTS_READ,
            "state": "xyz",
            "codeChallenge": pkce_challenge(VERIFIER).unwrap(),
            "codeChallengeMethod": "S256",
            "inviteCode": invite,
        })),
    )
    .await
}

fn code_from(redirect_to: &str) -> String {
    let url = url::Url::parse(redirect_to).unwrap();
    assert_eq!(
        url.query_pairs().find(|(k, _)| k == "state").unwrap().1,
        "xyz"
    );
    assert_eq!(url.query_pairs().find(|(k, _)| k == "app").unwrap().1, "1");
    url.query_pairs()
        .find(|(k, _)| k == "code")
        .unwrap()
        .1
        .into_owned()
}

async fn exchange(
    fx: &Fixture,
    client_id: &str,
    code: &str,
    verifier: &str,
) -> (StatusCode, Value) {
    call(
        &fx.state,
        Method::POST,
        &format!("{}/oauth/token", base(fx.company_id)),
        &[],
        Some(json!({
            "grantType": "authorization_code",
            "clientId": client_id,
            "code": code,
            "codeVerifier": verifier,
            "redirectUri": REDIRECT,
        })),
    )
    .await
}

async fn refresh(fx: &Fixture, client_id: &str, refresh_token: &str) -> (StatusCode, Value) {
    call(
        &fx.state,
        Method::POST,
        &format!("{}/oauth/token", base(fx.company_id)),
        &[],
        Some(json!({
            "grantType": "refresh_token",
            "clientId": client_id,
            "refreshToken": refresh_token,
        })),
    )
    .await
}

async fn read_requests(fx: &Fixture, company_id: Uuid, access: &str) -> (StatusCode, Value) {
    call(
        &fx.state,
        Method::GET,
        &format!("{}/v1/requests", base(company_id)),
        &[(CUSTOMER_AGENT_TOKEN_HEADER, access)],
        None,
    )
    .await
}

/// Consent → code → tokens → a read that sees only the consenting customer.
async fn connected(fx: &Fixture) -> (String, String, String) {
    let client_id = register_client(fx).await;
    let invite = issue_invite(fx, fx.customer_a).await;
    let (status, body) = authorize(fx, &client_id, &invite).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let code = code_from(body["redirectTo"].as_str().unwrap());
    let (status, tokens) = exchange(fx, &client_id, &code, VERIFIER).await;
    assert_eq!(status, StatusCode::OK, "{tokens}");
    assert_eq!(tokens["token_type"], "Bearer");
    assert_eq!(tokens["scope"], SCOPE_REQUESTS_READ);
    (
        client_id,
        tokens["access_token"].as_str().unwrap().to_string(),
        tokens["refresh_token"].as_str().unwrap().to_string(),
    )
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn consenting_customer_agent_reads_only_that_customers_requests(pool: PgPool) {
    let fx = fixture(pool).await;
    let (_, access, _) = connected(&fx).await;

    let (status, body) = read_requests(&fx, fx.company_id, &access).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["customer"]["name"], "Alice Tenant");
    let requests = body["requests"].as_array().unwrap();
    assert_eq!(requests.len(), 2, "only Alice's two requests: {body}");
    let rendered = body.to_string();
    assert!(
        !rendered.contains("Bob"),
        "another customer's request leaked: {rendered}"
    );
    assert!(
        !rendered.contains("internal triage note"),
        "internal request body leaked: {rendered}"
    );
    let linked = requests
        .iter()
        .find(|r| r["title"] == "Leaking tap in unit 4")
        .unwrap();
    assert_eq!(linked["work"]["state"], "in_progress");
    // The exclusion above is meaningful only because Bob's request exists.
    let bob_requests: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM customer_requests WHERE company_id=$1 AND customer_id=$2",
    )
    .bind(fx.company_id)
    .bind(fx.customer_b)
    .fetch_one(fx.state.company_db.as_ref().unwrap())
    .await
    .unwrap();
    assert_eq!(bob_requests, 1);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn customer_agent_token_is_not_a_company_principal(pool: PgPool) {
    let fx = fixture(pool).await;
    let (_, access, _) = connected(&fx).await;
    // The same credential presented as a company principal on a customer
    // mutation route must be refused, never admitted.
    let response = crate::company_os::customer_intake::router()
        .with_state(fx.state.clone())
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!(
                    "/api/company/companies/{}/customers",
                    fx.company_id
                ))
                .header("content-type", "application/json")
                .header(PRINCIPAL_TOKEN_HEADER, &access)
                .body(Body::from(json!({ "name": "forged" }).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    // And a company principal is not a customer-agent token.
    let (status, _) = read_requests(&fx, fx.company_id, &fx.owner_token).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn token_is_bound_to_its_company(pool: PgPool) {
    let fx = fixture(pool).await;
    let (_, access, _) = connected(&fx).await;
    let other = seed_company(fx.state.company_db.as_ref().unwrap(), "other-company").await;
    let (status, _) = read_requests(&fx, other, &access).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn admin_routes_require_an_owner_or_admin(pool: PgPool) {
    let fx = fixture(pool).await;
    let uri = format!("{}/admin/clients", base(fx.company_id));
    let body = json!({ "displayName": "Agent", "redirectUris": [REDIRECT] });
    let (status, _) = call(&fx.state, Method::POST, &uri, &[], Some(body.clone())).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = call(
        &fx.state,
        Method::POST,
        &uri,
        &[(PRINCIPAL_TOKEN_HEADER, fx.worker_token.as_str())],
        Some(body),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = call(
        &fx.state,
        Method::POST,
        &format!("{}/admin/invites", base(fx.company_id)),
        &[(PRINCIPAL_TOKEN_HEADER, fx.worker_token.as_str())],
        Some(json!({ "customerId": fx.customer_a })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn registration_refuses_unsafe_redirects(pool: PgPool) {
    let fx = fixture(pool).await;
    for uri in [
        "http://agent.example/callback",
        "https://agent.example/cb#frag",
        "https://user:pw@agent.example/cb",
        "javascript:alert(1)",
    ] {
        let (status, body) = call(
            &fx.state,
            Method::POST,
            &format!("{}/admin/clients", base(fx.company_id)),
            &[(PRINCIPAL_TOKEN_HEADER, fx.owner_token.as_str())],
            Some(json!({ "displayName": "Agent", "redirectUris": [uri] })),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{uri}: {body}");
    }
    let (status, _) = call(
        &fx.state,
        Method::POST,
        &format!("{}/admin/clients", base(fx.company_id)),
        &[(PRINCIPAL_TOKEN_HEADER, fx.owner_token.as_str())],
        Some(json!({ "displayName": "Native", "redirectUris": ["http://127.0.0.1:8765/cb"] })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn authorization_requests_must_match_the_registration(pool: PgPool) {
    let fx = fixture(pool).await;
    let client_id = register_client(&fx).await;
    async fn preview(
        fx: &Fixture,
        client: &str,
        redirect: &str,
        scope: &str,
    ) -> (StatusCode, Value) {
        call(
            &fx.state,
            Method::POST,
            &format!("{}/oauth/client-preview", base(fx.company_id)),
            &[],
            Some(json!({ "clientId": client, "redirectUri": redirect, "scope": scope })),
        )
        .await
    }
    let (status, body) = preview(&fx, &client_id, REDIRECT, SCOPE_REQUESTS_READ).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["clientName"], "Pocket Assistant");
    let unknown = "pa_00000000000000000000000000000000";
    let (_, body) = preview(&fx, unknown, REDIRECT, SCOPE_REQUESTS_READ).await;
    assert_eq!(body["error"], "invalid_client");
    let (_, body) = preview(
        &fx,
        &client_id,
        "https://evil.example/callback",
        SCOPE_REQUESTS_READ,
    )
    .await;
    assert_eq!(body["error"], "invalid_request");
    let (_, body) = preview(&fx, &client_id, REDIRECT, "customer:requests.write").await;
    assert_eq!(body["error"], "invalid_scope");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn invites_are_single_use(pool: PgPool) {
    let fx = fixture(pool).await;
    let client_id = register_client(&fx).await;
    let invite = issue_invite(&fx, fx.customer_a).await;
    let (status, _) = authorize(&fx, &client_id, &invite).await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = authorize(&fx, &client_id, &invite).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["code"], "invite_invalid_or_expired");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn code_exchange_requires_the_pkce_verifier_and_is_single_use(pool: PgPool) {
    let fx = fixture(pool).await;
    let client_id = register_client(&fx).await;
    let invite = issue_invite(&fx, fx.customer_a).await;
    let (_, body) = authorize(&fx, &client_id, &invite).await;
    let code = code_from(body["redirectTo"].as_str().unwrap());

    let wrong = "a-completely-different-verifier-0123456789-xyzxyz";
    let (status, body) = exchange(&fx, &client_id, &code, wrong).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"], "invalid_grant");

    let (status, tokens) = exchange(&fx, &client_id, &code, VERIFIER).await;
    assert_eq!(status, StatusCode::OK, "{tokens}");
    let access = tokens["access_token"].as_str().unwrap();

    // Replaying the code is refused and revokes what it already issued.
    let (status, body) = exchange(&fx, &client_id, &code, VERIFIER).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"], "invalid_grant");
    let (status, _) = read_requests(&fx, fx.company_id, access).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn refresh_rotates_and_reuse_ends_the_consent(pool: PgPool) {
    let fx = fixture(pool).await;
    let (client_id, _, first_refresh) = connected(&fx).await;

    let (status, rotated) = refresh(&fx, &client_id, &first_refresh).await;
    assert_eq!(status, StatusCode::OK, "{rotated}");
    let second_access = rotated["access_token"].as_str().unwrap().to_string();
    let (status, _) = read_requests(&fx, fx.company_id, &second_access).await;
    assert_eq!(status, StatusCode::OK);

    // The rotated-away refresh token comes back: treat it as stolen.
    let (status, body) = refresh(&fx, &client_id, &first_refresh).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"], "invalid_grant");
    let (status, _) = read_requests(&fx, fx.company_id, &second_access).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let consent_status: String = sqlx::query_scalar(
        "SELECT status FROM company_customer_agent_consents WHERE company_id=$1",
    )
    .bind(fx.company_id)
    .fetch_one(fx.state.company_db.as_ref().unwrap())
    .await
    .unwrap();
    assert_eq!(consent_status, "revoked");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn company_revocation_cuts_the_agent_off(pool: PgPool) {
    let fx = fixture(pool).await;
    let (_, access, refresh_token) = connected(&fx).await;
    let (status, body) = call(
        &fx.state,
        Method::GET,
        &format!(
            "{}/admin/consents?customerId={}",
            base(fx.company_id),
            fx.customer_a
        ),
        &[(PRINCIPAL_TOKEN_HEADER, fx.owner_token.as_str())],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let consent_id = body["consents"][0]["id"].as_str().unwrap().to_string();
    assert_eq!(body["consents"][0]["status"], "active");

    let (status, _) = call(
        &fx.state,
        Method::POST,
        &format!("{}/admin/consents/{consent_id}/revoke", base(fx.company_id)),
        &[(PRINCIPAL_TOKEN_HEADER, fx.owner_token.as_str())],
        Some(json!({ "reason": "customer asked by phone" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = read_requests(&fx, fx.company_id, &access).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = refresh(&fx, "unused", &refresh_token).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn agent_disconnect_revokes_the_consent(pool: PgPool) {
    let fx = fixture(pool).await;
    let (client_id, access, refresh_token) = connected(&fx).await;
    let (status, _) = call(
        &fx.state,
        Method::POST,
        &format!("{}/oauth/revoke", base(fx.company_id)),
        &[],
        Some(json!({ "token": refresh_token, "clientId": client_id })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = read_requests(&fx, fx.company_id, &access).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[test]
fn pkce_matches_the_rfc_7636_example() {
    // RFC 7636 Appendix B.
    assert_eq!(
        pkce_challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk").as_deref(),
        Some("E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM")
    );
    assert!(pkce_challenge("too-short").is_none());
}
