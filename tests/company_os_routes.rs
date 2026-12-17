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
use company_os_api::control_plane::{
    CommandEnvelope, ControlCommand, ControlQuery, QueryEnvelope, CONTROL_PROTOCOL_SCHEMA,
};
use std::path::PathBuf;
use tower::ServiceExt;
use uuid::Uuid;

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
async fn route_human_working_preferences() {
    let company = "00000000-0000-0000-0000-000000000001";
    let membership = "00000000-0000-0000-0000-000000000002";
    let task = "00000000-0000-0000-0000-000000000003";
    let events = format!("/api/company/companies/{company}/human-preferences/{membership}/events");
    assert_route_exists("GET", &events).await;
    assert_route_exists("POST", &events).await;
    assert_route_exists(
        "POST",
        &format!("/api/company/companies/{company}/tasks/{task}/human-preference-subject"),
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

#[tokio::test]
async fn control_v2_routes_are_composed_behind_outer_bearer_auth() {
    const OUTER_BEARER: &str = "control-v2-route-test";
    let previous_bearer = std::env::var_os("HSM_COMPANY_API_BEARER_TOKEN");
    std::env::set_var("HSM_COMPANY_API_BEARER_TOKEN", OUTER_BEARER);

    let company_id = Uuid::new_v4();
    let work_id = Uuid::new_v4();
    let query = serde_json::to_vec(&QueryEnvelope {
        schema: CONTROL_PROTOCOL_SCHEMA.into(),
        request_id: Uuid::new_v4(),
        company_id,
        query: ControlQuery::GetOperatingContext { work_id },
    })
    .unwrap();
    let command = serde_json::to_vec(&CommandEnvelope {
        schema: CONTROL_PROTOCOL_SCHEMA.into(),
        command_id: Uuid::new_v4(),
        company_id,
        work_id,
        run_id: None,
        idempotency_key: "control-v2-route-test".into(),
        offer_token: "opaque-control-v2-route-test-offer".into(),
        command: ControlCommand::ClaimWork {
            selection_decision_id: None,
        },
    })
    .unwrap();

    for (path, body) in [
        ("/api/company/control/v2/query", query),
        ("/api/company/control/v2/command", command),
    ] {
        let unauthorized = console_router(test_state())
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(path)
                    .header("content-type", "application/json")
                    .body(Body::from(body.clone()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED, "{path}");

        let routed = console_router(test_state())
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(path)
                    .header("content-type", "application/json")
                    .header("authorization", format!("Bearer {OUTER_BEARER}"))
                    .body(Body::from(body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(routed.status(), StatusCode::SERVICE_UNAVAILABLE, "{path}");
    }

    match previous_bearer {
        Some(value) => std::env::set_var("HSM_COMPANY_API_BEARER_TOKEN", value),
        None => std::env::remove_var("HSM_COMPANY_API_BEARER_TOKEN"),
    }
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

#[tokio::test]
async fn route_trigger_manual_deliver() {
    assert_route_exists(
        "POST",
        "/api/company/companies/00000000-0000-0000-0000-000000000001/trigger-subscriptions/00000000-0000-0000-0000-000000000002/deliver",
    )
    .await;
}

#[tokio::test]
async fn route_webhook_trigger_deliver() {
    assert_route_exists(
        "POST",
        "/api/company/webhooks/triggers/00000000-0000-0000-0000-000000000002",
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
async fn route_executor_connections() {
    assert_route_exists(
        "GET",
        "/api/company/connectors/executor/connections?integration=google_gmail",
    )
    .await;
}

#[tokio::test]
async fn route_executor_sync() {
    assert_route_exists(
        "POST",
        "/api/company/companies/00000000-0000-0000-0000-000000000001/connectors/executor/sync",
    )
    .await;
}

#[tokio::test]
async fn route_production_readiness_contract() {
    assert_route_exists("GET", "/api/company/production-readiness/contract").await;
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
async fn route_extension_registry() {
    assert_route_exists(
        "GET",
        "/api/company/companies/00000000-0000-0000-0000-000000000001/extensions",
    )
    .await;
    assert_route_exists(
        "GET",
        "/api/company/companies/00000000-0000-0000-0000-000000000001/extensions/acme.salesforce",
    )
    .await;
    assert_route_exists(
        "POST",
        "/api/company/companies/00000000-0000-0000-0000-000000000001/extensions/acme.salesforce/negotiate",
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

#[tokio::test]
async fn route_runtime_policy_deltas() {
    assert_route_exists(
        "GET",
        "/api/company/companies/00000000-0000-0000-0000-000000000001/runtime-policy/deltas",
    )
    .await;
}

#[tokio::test]
async fn route_runtime_policy_delta_review() {
    assert_route_exists(
        "POST",
        "/api/company/companies/00000000-0000-0000-0000-000000000001/runtime-policy/deltas/00000000-0000-0000-0000-000000000002/review",
    )
    .await;
}

#[tokio::test]
async fn route_runtime_policy_active() {
    assert_route_exists(
        "GET",
        "/api/company/companies/00000000-0000-0000-0000-000000000001/runtime-policy/active",
    )
    .await;
}

#[tokio::test]
async fn route_runtime_policy_activate_delta() {
    assert_route_exists(
        "POST",
        "/api/company/companies/00000000-0000-0000-0000-000000000001/runtime-policy/deltas/00000000-0000-0000-0000-000000000002/activate",
    )
    .await;
}

#[tokio::test]
async fn route_trace_skill_promotions() {
    assert_route_exists(
        "GET",
        "/api/company/companies/00000000-0000-0000-0000-000000000001/trace-skill-promotions",
    )
    .await;
}

#[tokio::test]
async fn route_context_map_proposals() {
    assert_route_exists(
        "GET",
        "/api/company/companies/00000000-0000-0000-0000-000000000001/context-map-proposals",
    )
    .await;
}

#[tokio::test]
async fn route_context_map_proposal_verify() {
    assert_route_exists(
        "POST",
        "/api/company/companies/00000000-0000-0000-0000-000000000001/context-map-proposals/00000000-0000-0000-0000-000000000003/verify",
    )
    .await;
}

#[tokio::test]
async fn route_trace_skill_proposal() {
    assert_route_exists(
        "POST",
        "/api/company/companies/00000000-0000-0000-0000-000000000001/traces/00000000-0000-0000-0000-000000000002/skill-proposals",
    )
    .await;
}

#[tokio::test]
async fn route_trace_skill_verify() {
    assert_route_exists(
        "POST",
        "/api/company/companies/00000000-0000-0000-0000-000000000001/trace-skill-promotions/00000000-0000-0000-0000-000000000003/verify",
    )
    .await;
}

#[tokio::test]
async fn route_reflex_queue() {
    assert_route_exists(
        "GET",
        "/api/company/companies/00000000-0000-0000-0000-000000000001/trace-skill-promotions/reflex-queue",
    )
    .await;
}

#[tokio::test]
async fn route_schema_catalog_sources() {
    assert_route_exists(
        "GET",
        "/api/company/companies/00000000-0000-0000-0000-000000000001/schema-catalog/sources",
    )
    .await;
}

#[tokio::test]
async fn route_customers() {
    assert_route_exists(
        "GET",
        "/api/company/companies/00000000-0000-0000-0000-000000000001/customers",
    )
    .await;
}

#[tokio::test]
async fn route_customer_requests() {
    assert_route_exists(
        "GET",
        "/api/company/companies/00000000-0000-0000-0000-000000000001/customer-requests",
    )
    .await;
}

#[tokio::test]
async fn route_customer_request_promote_task() {
    assert_route_exists(
        "POST",
        "/api/company/companies/00000000-0000-0000-0000-000000000001/customer-requests/00000000-0000-0000-0000-000000000002/promote-task",
    )
    .await;
}

#[tokio::test]
async fn route_trace_router_active() {
    assert_route_exists(
        "GET",
        "/api/company/companies/00000000-0000-0000-0000-000000000001/trace-router/active",
    )
    .await;
}

#[tokio::test]
async fn route_blob_artifacts_list() {
    assert_route_exists(
        "GET",
        "/api/company/companies/00000000-0000-0000-0000-000000000001/blob-artifacts",
    )
    .await;
}

#[tokio::test]
async fn route_blob_artifact_content_readback() {
    assert_route_exists(
        "GET",
        "/api/company/companies/00000000-0000-0000-0000-000000000001/blob-artifacts/00000000-0000-0000-0000-000000000002/content",
    )
    .await;
}

#[tokio::test]
async fn route_trace_skill_re_run() {
    assert_route_exists(
        "POST",
        "/api/company/companies/00000000-0000-0000-0000-000000000001/trace-skill-promotions/00000000-0000-0000-0000-000000000003/re-run",
    )
    .await;
}

#[tokio::test]
async fn route_db_intelligence_preview() {
    assert_route_exists(
        "POST",
        "/api/company/companies/00000000-0000-0000-0000-000000000001/intelligence/db-preview",
    )
    .await;
}

#[tokio::test]
async fn route_runtime_policy_verify() {
    assert_route_exists(
        "POST",
        "/api/company/companies/00000000-0000-0000-0000-000000000001/runtime-policy/deltas/00000000-0000-0000-0000-000000000002/verify",
    )
    .await;
}

#[tokio::test]
async fn route_cxo_dashboards() {
    assert_route_exists(
        "GET",
        "/api/company/companies/00000000-0000-0000-0000-000000000001/intelligence/dashboards",
    )
    .await;
}

#[tokio::test]
async fn route_cxo_db_preview_promote() {
    assert_route_exists(
        "POST",
        "/api/company/companies/00000000-0000-0000-0000-000000000001/intelligence/db-preview/promote",
    )
    .await;
}

#[tokio::test]
async fn route_runtime_console() {
    assert_route_exists(
        "GET",
        "/api/company/companies/00000000-0000-0000-0000-000000000001/runtime/console",
    )
    .await;
}

#[tokio::test]
async fn route_runtime_mesh_pairing() {
    assert_route_exists(
        "GET",
        "/api/company/companies/00000000-0000-0000-0000-000000000001/runtime/mesh-pairing",
    )
    .await;
}

#[tokio::test]
async fn route_intelligence_attentions() {
    assert_route_exists(
        "GET",
        "/api/company/companies/00000000-0000-0000-0000-000000000001/intelligence/attentions",
    )
    .await;
}

#[tokio::test]
async fn route_intelligence_dreams() {
    assert_route_exists(
        "GET",
        "/api/company/companies/00000000-0000-0000-0000-000000000001/intelligence/dreams",
    )
    .await;
}

#[tokio::test]
async fn route_runtime_policy_import_best_config() {
    assert_route_exists(
        "POST",
        "/api/company/companies/00000000-0000-0000-0000-000000000001/runtime-policy/import-best-config",
    )
    .await;
}

// ── Living world (family `living-world`) ────────────────────────────────────

#[tokio::test]
async fn route_world_reads() {
    let base = "/api/company/companies/00000000-0000-0000-0000-000000000001/world";
    for path in [
        base.to_string(),
        format!("{base}/guide"),
        format!("{base}/definitions"),
        format!("{base}/definitions/00000000-0000-0000-0000-000000000002"),
        format!("{base}/state"),
        format!("{base}/events"),
    ] {
        assert_route_exists("GET", &path).await;
    }
}

#[tokio::test]
async fn route_world_mutations() {
    let base = "/api/company/companies/00000000-0000-0000-0000-000000000001/world";
    for path in [
        format!("{base}/definitions"),
        format!("{base}/definitions/00000000-0000-0000-0000-000000000002/decision"),
        format!("{base}/heads/invoice-total/rollback"),
        format!("{base}/heads/overdue%3F/retire"),
        format!("{base}/calls"),
        format!("{base}/requests"),
    ] {
        assert_route_exists("POST", &path).await;
    }
}
