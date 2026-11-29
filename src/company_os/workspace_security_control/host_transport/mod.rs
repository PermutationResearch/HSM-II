//! Authenticated report transport only; no native launcher or policy enforcement.

mod auth;
mod ingress;
mod observer_ingress;
mod observer_snapshot;
mod operator;
mod snapshot;

use axum::{
    extract::Extension,
    http::StatusCode,
    routing::{get, post},
    Json, Router,
};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::console::ConsoleState;

type ApiError = (StatusCode, Json<Value>);

#[derive(Clone, Copy)]
struct Config {
    enabled: bool,
}

pub(super) fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/workspace-security/hosts/credentials",
            post(operator::issue),
        )
        .route(
            "/api/company/companies/:company_id/workspace-security/hosts/credentials/revoke",
            post(operator::revoke),
        )
        .route(
            "/api/company/companies/:company_id/workspace-security/hosts/:host_id/policy",
            get(ingress::policy),
        )
        .route(
            "/api/company/companies/:company_id/workspace-security/hosts/:host_id/acknowledgements",
            post(ingress::acknowledge),
        )
        .route(
            "/api/company/companies/:company_id/workspace-security/hosts/:host_id/telemetry",
            post(ingress::telemetry),
        )
        .route(
            "/api/company/companies/:company_id/workspace-security/hosts/:host_id/observer-events",
            post(observer_ingress::ingest),
        )
        .route(
            "/api/company/companies/:company_id/workspace-security/host-observer-status",
            get(observer_snapshot::read),
        )
        .route(
            "/api/company/companies/:company_id/workspace-security/host-status",
            get(snapshot::read),
        )
        .layer(Extension(Config {
            enabled: [
                "HSM_MACOS_WORKSPACE_SECURITY_CONTROL_PLANE",
                "HSM_MACOS_WORKSPACE_HOST_TRANSPORT",
            ]
            .iter()
            .all(|key| std::env::var(key).ok().as_deref() == Some("1")),
        }))
}

/// Only these concrete host report routes replace principal admission with host authentication.
pub(crate) fn host_mutation_path(path: &str) -> bool {
    let Some(suffix) = path.strip_prefix("/api/company/companies/") else {
        return false;
    };
    let parts: Vec<_> = suffix.split('/').collect();
    parts.len() == 5
        && Uuid::parse_str(parts[0]).is_ok_and(|id| !id.is_nil())
        && parts[1] == "workspace-security"
        && parts[2] == "hosts"
        && Uuid::parse_str(parts[3]).is_ok_and(|id| !id.is_nil())
        && matches!(
            parts[4],
            "acknowledgements" | "telemetry" | "observer-events"
        )
}

fn error(status: StatusCode, reason: &str) -> ApiError {
    (status, Json(json!({"error":reason,"reason_code":reason})))
}

async fn refused(
    state: &ConsoleState,
    company: Uuid,
    actor: &str,
    status: StatusCode,
    reason: &str,
) -> ApiError {
    let result = error(status, reason);
    crate::company_os::http_worker::record_governance_refusal(
        state,
        company,
        actor,
        "company_mutation_refused",
        "macos_workspace_host",
        company.to_string(),
        status,
        &result.1 .0,
    )
    .await;
    result
}
