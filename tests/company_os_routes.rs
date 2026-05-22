//! Endpoint-level integration tests for the Company OS router.
//!
//! These verify that every sub-module router is actually `.merge()`d into the
//! live router, preventing the class of bug where a file exists but its routes
//! are unreachable because `mod foo;` or `.merge(foo::router())` was forgotten.
//!
//! No database is required — the tests only check that the route *matches*
//! (returns 401 Unauthorized from the auth middleware, or 200 for /health),
//! as opposed to 404 Not Found (route not registered).

use axum::body::Body;
use axum::http::{Request, StatusCode};
use std::path::PathBuf;
use tower::ServiceExt;

use hyper_stigmergy::console::{console_router, ConsoleState};

fn test_state() -> ConsoleState {
    ConsoleState::new(PathBuf::from("/tmp/hsm-test"), None)
}

async fn assert_route_exists(method: &str, path: &str) {
    let app = console_router(test_state());
    let req = Request::builder()
        .method(method)
        .uri(path)
        .body(Body::empty())
        .unwrap();

    let resp = app.oneshot(req).await.unwrap();
    let status = resp.status();

    assert_ne!(
        status,
        StatusCode::NOT_FOUND,
        "Route {method} {path} returned 404 — is the sub-module router merged?"
    );
    assert_ne!(
        status,
        StatusCode::METHOD_NOT_ALLOWED,
        "Route {method} {path} returned 405 — method not registered for this path"
    );
}

// ── Health ───────────────────────────────────────────────────────────────────

#[tokio::test]
async fn health_endpoint_reachable() {
    assert_route_exists("GET", "/api/company/health").await;
}

// ── Core inline routes ──────────────────────────────────────────────────────

#[tokio::test]
async fn route_companies_list() {
    assert_route_exists("GET", "/api/company/companies").await;
}

#[tokio::test]
async fn route_company_dashboard() {
    assert_route_exists(
        "GET",
        "/api/company/companies/00000000-0000-0000-0000-000000000001/dashboard",
    )
    .await;
}

#[tokio::test]
async fn route_agent_chat() {
    assert_route_exists(
        "POST",
        "/api/company/companies/00000000-0000-0000-0000-000000000001/agent-chat",
    )
    .await;
}

#[tokio::test]
async fn route_tasks() {
    assert_route_exists(
        "GET",
        "/api/company/companies/00000000-0000-0000-0000-000000000001/tasks",
    )
    .await;
}

#[tokio::test]
async fn route_goals() {
    assert_route_exists(
        "GET",
        "/api/company/companies/00000000-0000-0000-0000-000000000001/goals",
    )
    .await;
}

// ── connectors sub-module (was dead before fix) ─────────────────────────────

#[tokio::test]
async fn route_connectors_catalog() {
    assert_route_exists(
        "GET",
        "/api/company/companies/00000000-0000-0000-0000-000000000001/connectors/catalog",
    )
    .await;
}

#[tokio::test]
async fn route_connector_accounts() {
    assert_route_exists(
        "GET",
        "/api/company/companies/00000000-0000-0000-0000-000000000001/connector-accounts",
    )
    .await;
}

#[tokio::test]
async fn route_connector_sessions() {
    assert_route_exists(
        "GET",
        "/api/company/companies/00000000-0000-0000-0000-000000000001/connector-sessions",
    )
    .await;
}

#[tokio::test]
async fn route_trigger_subscriptions() {
    assert_route_exists(
        "GET",
        "/api/company/companies/00000000-0000-0000-0000-000000000001/trigger-subscriptions",
    )
    .await;
}

#[tokio::test]
async fn route_connectors_discover() {
    assert_route_exists(
        "POST",
        "/api/company/companies/00000000-0000-0000-0000-000000000001/connectors/discover",
    )
    .await;
}

#[tokio::test]
async fn route_trigger_delivery_log() {
    assert_route_exists(
        "GET",
        "/api/company/companies/00000000-0000-0000-0000-000000000001/trigger-delivery-log",
    )
    .await;
}

#[tokio::test]
async fn route_connector_session_templates() {
    assert_route_exists(
        "GET",
        "/api/company/companies/00000000-0000-0000-0000-000000000001/connector-session-templates",
    )
    .await;
}

#[tokio::test]
async fn route_apply_role_template() {
    assert_route_exists(
        "POST",
        "/api/company/companies/00000000-0000-0000-0000-000000000001/connector-sessions/apply-role-template",
    )
    .await;
}

// ── executor_bridge sub-module (was dead before fix) ────────────────────────

#[tokio::test]
async fn route_executor_status() {
    assert_route_exists("GET", "/api/company/connectors/executor/status").await;
}

#[tokio::test]
async fn route_executor_connect_url() {
    assert_route_exists("GET", "/api/company/connectors/executor/connect-url").await;
}

#[tokio::test]
async fn route_executor_sync() {
    assert_route_exists(
        "POST",
        "/api/company/companies/00000000-0000-0000-0000-000000000001/connectors/executor/sync",
    )
    .await;
}

// ── Other sub-module routers (regression guard) ─────────────────────────────

#[tokio::test]
async fn route_agents() {
    assert_route_exists(
        "GET",
        "/api/company/companies/00000000-0000-0000-0000-000000000001/agents",
    )
    .await;
}

#[tokio::test]
async fn route_memory_artifacts() {
    assert_route_exists(
        "GET",
        "/api/company/companies/00000000-0000-0000-0000-000000000001/memory/artifacts",
    )
    .await;
}

#[tokio::test]
async fn route_runtime_activity() {
    assert_route_exists("GET", "/api/company/runtime/activity").await;
}

#[tokio::test]
async fn route_improvement_runs() {
    assert_route_exists(
        "GET",
        "/api/company/companies/00000000-0000-0000-0000-000000000001/improvement-runs",
    )
    .await;
}
