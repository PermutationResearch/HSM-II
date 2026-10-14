use super::*;
use axum::{
    body::{to_bytes, Body},
    http::Request,
    Router,
};
use tower::ServiceExt;
use uuid::Uuid;
const COMPANY: &str = "10000000-0000-0000-0000-000000000001";
async fn call(app: &Router, path: &str, principal: &str, body: Value) -> (u16, Value) {
    let req = Request::builder()
        .method("POST")
        .uri(format!(
            "/api/company/companies/{COMPANY}/human-access/outside-agents{path}"
        ))
        .header("content-type", "application/json")
        .header("x-hsm-principal-token", principal)
        .body(Body::from(body.to_string()))
        .unwrap();
    let response = app.clone().oneshot(req).await.unwrap();
    let status = response.status().as_u16();
    let value =
        serde_json::from_slice(&to_bytes(response.into_body(), 65536).await.unwrap()).unwrap();
    (status, value)
}
async fn grant(app: &Router, client: &str, mode: &str) -> Value {
    let (s,v)=call(app,"/requests","bridge-test",json!({"client_id":client,"client_name":"Spoofed Name","redirect_uri":"http://127.0.0.1:8484/callback","code_challenge":"E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM","state":"original-state","resource":"https://example.com/mcp","device_id":"engine-device"})).await;
    assert_eq!(s, 200, "request: {v}");
    let id = v["request_id"].as_str().unwrap();
    let (s, v) = call(
        app,
        &format!("/requests/{id}/decision"),
        "bridge-test",
        json!({"decision":"approve"}),
    )
    .await;
    assert_eq!(s, 403, "an agent cannot approve itself: {v}");
    let (s, v) = call(
        app,
        &format!("/requests/{id}/decision"),
        "human-test",
        json!({"decision":"approve","mode":mode,"project_ids":["project-one"]}),
    )
    .await;
    assert_eq!(s, 200, "consent: {v}");
    let url = url::Url::parse(v["redirect_to"].as_str().unwrap()).unwrap();
    let pairs: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
    assert_eq!(pairs.get("state").unwrap(), "original-state");
    let code = pairs.get("code").unwrap();
    let (s,v)=call(app,"/token","bridge-test",json!({"grant_type":"authorization_code","code":code,"client_id":client,"redirect_uri":"http://127.0.0.1:8484/callback","code_verifier":"wrong-verifier-xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx","resource":"https://example.com/mcp"})).await;
    assert_eq!(s, 400, "wrong PKCE must fail: {v}");
    assert_eq!(v["error"], "invalid_grant");
    let exchange = json!({"grant_type":"authorization_code","code":code,"client_id":client,"redirect_uri":"http://127.0.0.1:8484/callback","code_verifier":"dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk","resource":"https://example.com/mcp"});
    let (s, tokens) = call(app, "/token", "bridge-test", exchange.clone()).await;
    assert_eq!(s, 200, "exchange: {tokens}");
    let (s, v) = call(app, "/token", "bridge-test", exchange).await;
    assert_eq!(s, 400, "code replay must fail: {v}");
    tokens
}
#[tokio::test]
async fn actual_host_handlers_enforce_consent_pkce_refresh_receipts_and_root_revocation() {
    std::env::set_var(
        "HSM_COMPANY_OS_REMOTE_MCP_RESOURCE",
        "https://example.com/mcp",
    );
    let pool = sqlx::PgPool::connect(
        &std::env::var("OUTSIDE_AGENTS_TEST_DATABASE_URL")
            .expect("run scripts/test-company-os-outside-agents.sh"),
    )
    .await
    .unwrap();
    let company = Uuid::parse_str(COMPANY).unwrap();
    let runtime = sqlx::postgres::PgPoolOptions::new()
        .max_connections(2)
        .after_connect(|connection, _| {
            Box::pin(async move {
                sqlx::query("SET ROLE hsm_company_runtime")
                    .execute(connection)
                    .await?;
                Ok(())
            })
        })
        .connect(&std::env::var("OUTSIDE_AGENTS_TEST_DATABASE_URL").unwrap())
        .await
        .unwrap();
    let app = outside_agents::router().with_state(crate::console::ConsoleState {
        company_db: Some(runtime.clone()),
    });
    let (status, value)=call(&app,"/clients","bridge-test",json!({"client_name":"Invalid Callback","redirect_uris":["https://client.example/callback?state=fixed"]})).await;
    assert_eq!(
        status, 400,
        "registered callback cannot collide with OAuth response keys: {value}"
    );
    let (s, v) = call(
        &app,
        "/clients",
        "bridge-test",
        json!({"client_name":"Actual Client","redirect_uris":["http://127.0.0.1:8484/callback"]}),
    )
    .await;
    assert_eq!(s, 200, "register: {v}");
    let client = v["client_id"].as_str().unwrap();
    let tokens = grant(&app, client, "read_only").await;
    let access = tokens["access_token"].as_str().unwrap();
    let refresh = tokens["refresh_token"].as_str().unwrap();
    let (s, v) = call(&app, "/introspect", "bridge-test", json!({"token":access})).await;
    assert_eq!(s, 200);
    assert_eq!(v["active"], true);
    assert_eq!(v["grant"]["client_name"], "Actual Client");
    assert_eq!(v["grant"]["device_id"], "engine-device");
    let grant_id = v["grant"]["id"].as_str().unwrap().to_owned();
    let (s, v) = call(
        &app,
        "/actions",
        "bridge-test",
        json!({"token":access,"tool":"send_message","outcome":"authorized"}),
    )
    .await;
    assert_eq!(s, 403, "read grant cannot mutate: {v}");
    let (s, v) = call(
        &app,
        "/actions",
        "bridge-test",
        json!({"token":access,"tool":"read_chat","outcome":"authorized"}),
    )
    .await;
    assert_eq!(s, 200);
    let action = v["action_id"].clone();
    let (s, v) = call(
        &app,
        "/actions",
        "bridge-test",
        json!({"token":access,"tool":"read_chat","outcome":"succeeded","action_id":action}),
    )
    .await;
    assert_eq!(s, 200, "settle receipt: {v}");
    let rotate = json!({"grant_type":"refresh_token","refresh_token":refresh,"client_id":client,"resource":"https://example.com/mcp"});
    let (s, v) = call(&app, "/token", "bridge-test", rotate.clone()).await;
    assert_eq!(s, 200, "refresh: {v}");
    let fresh = v["access_token"].clone();
    assert_ne!(v["refresh_token"], refresh);
    let (s, v) = call(&app, "/token", "bridge-test", rotate).await;
    assert_eq!(s, 400, "refresh replay: {v}");
    let (s, v) = call(
        &app,
        &format!("/grants/{grant_id}/revoke"),
        "human-test",
        json!({}),
    )
    .await;
    assert_eq!(s, 200, "revoke: {v}");
    let (s, v) = call(&app, "/introspect", "bridge-test", json!({"token":fresh})).await;
    assert_eq!(s, 200);
    assert_eq!(v["active"], false);
    let tokens = grant(&app, client, "manage_chats").await;
    let access = tokens["access_token"].as_str().unwrap();
    let (s, v) = call(
        &app,
        "/actions",
        "bridge-test",
        json!({"token":access,"tool":"send_message","outcome":"authorized"}),
    )
    .await;
    assert_eq!(s, 200, "manage ceiling: {v}");
    sqlx::query("UPDATE human_devices SET status='revoked'")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE human_devices SET status='active'")
        .execute(&pool)
        .await
        .unwrap();
    let (_, v) = call(&app, "/introspect", "bridge-test", json!({"token":access})).await;
    assert_eq!(v["active"], false, "reactivation cannot revive old grant");
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company)
        .execute(&mut *tx)
        .await
        .unwrap();
    let refusals: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM governance_events WHERE action='outside_agent_refused'",
    )
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    assert!(refusals >= 6, "refusals must leave receipts");
    let raw: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM governance_events WHERE payload::text LIKE '%hsmp_%'",
    )
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    assert_eq!(raw, 0, "receipts never contain raw credentials");
    tx.commit().await.unwrap();
    runtime.close().await;
    pool.close().await;
}
