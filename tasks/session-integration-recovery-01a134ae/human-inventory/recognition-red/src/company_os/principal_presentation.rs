//! Presented-principal gate for Company OS reads.
//!
//! Mutation admission already authenticates the principal token on every
//! company mutation. Reads were transport-only: a caller holding the host
//! bearer, or a proxy that lends it (the Console CLI proxy), reached read
//! handlers that never looked at `x-hsm-principal-token`, so any string in that
//! header read any tenant (2026-09-30 teardown, LB-1).
//!
//! A caller that presents a principal token is claiming a company identity.
//! This layer holds it to that claim: the read must name exactly one company,
//! and the token must authenticate for it. Requests without a principal token
//! keep today's behaviour; they come from host-transport callers that hold
//! the bearer itself.
//!
//! The layer runs only after the transport bearer has been checked, so it is
//! never an oracle for principal tokens to a caller without the bearer. Like
//! mutation admission's own authentication refusals, it writes no ledger
//! receipt: the token is unauthenticated input, and a receipt keyed by it would
//! let anyone with the bearer write into any company's governance ledger.

pub(crate) mod scope;

use axum::{
    extract::{Request, State},
    http::{HeaderMap, Method, StatusCode},
    middleware::Next,
    response::Response,
    Json,
};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::console::ConsoleState;

use scope::{classify, ReadScope, Refusal};

fn header_value<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

fn refusal(status: StatusCode, code: &str, error: &str) -> (StatusCode, Json<Value>) {
    (status, Json(json!({ "error": error, "code": code })))
}

fn scope_refusal(refusal_kind: Refusal) -> (StatusCode, Json<Value>) {
    let (status, error) = match refusal_kind {
        Refusal::CompanyMismatch => (
            StatusCode::FORBIDDEN,
            "the request names more than one company for this principal",
        ),
        Refusal::CompanyUnbound => (
            StatusCode::UNAUTHORIZED,
            "a principal token must be presented for exactly one company",
        ),
        Refusal::TenantListing => (
            StatusCode::FORBIDDEN,
            "a company principal cannot list every company",
        ),
    };
    refusal(status, refusal_kind.code(), error)
}

pub(crate) async fn require_presented_principal(
    State(state): State<ConsoleState>,
    request: Request,
    next: Next,
) -> Result<Response, (StatusCode, Json<Value>)> {
    // Decide synchronously and keep only owned values: a borrow of `request`
    // held across an await would make this middleware's future `!Send`.
    let (scope, token) = {
        let headers = request.headers();
        let path = request.uri().path();
        let token = header_value(
            headers,
            super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
        );
        let scope = classify(
            matches!(*request.method(), Method::GET | Method::HEAD),
            path,
            request.uri().query(),
            token.is_some(),
            header_value(headers, super::http_ops::PRINCIPAL_COMPANY_HEADER),
        );
        // Without a valid transport bearer the route's own bearer layer
        // refuses the request; answering here first would leak whether the
        // principal token is valid.
        let transport_ok = super::http_ops::require_company_api_transport(headers, path).is_ok();
        // A configured platform principal has explicit cross-company authority.
        // Verify it independently from the transport bearer before bypassing
        // company-token verification; tenant tokens still take the scoped path.
        if transport_ok && super::http_ops::platform_read_principal(headers).is_some() {
            return Ok(next.run(request).await);
        }
        match token {
            Some(token) if transport_ok && !matches!(scope, ReadScope::Unchecked) => {
                (scope, token.to_owned())
            }
            _ => return Ok(next.run(request).await),
        }
    };
    let Some(pool) = state.company_db.as_ref() else {
        return Err(super::no_db());
    };
    let company_id = match scope {
        ReadScope::Unchecked => unreachable!("returned above"),
        ReadScope::Refuse(kind) => return Err(scope_refusal(kind)),
        ReadScope::Company(company_id) => company_id,
        ReadScope::Task { task_id, claimed } => {
            let owner: Option<Uuid> =
                sqlx::query_scalar("SELECT company_id FROM tasks WHERE id=$1")
                    .bind(task_id)
                    .fetch_optional(pool)
                    .await
                    .map_err(|error| super::db_err("presented principal task company", error))?;
            let Some(owner) = owner else {
                return Err(refusal(
                    StatusCode::NOT_FOUND,
                    "task_not_found",
                    "task not found",
                ));
            };
            if claimed.is_some_and(|claimed| claimed != owner) {
                return Err(scope_refusal(Refusal::CompanyMismatch));
            }
            owner
        }
    };
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| super::tenant_context_db_err("presented principal tenant", error))?;
    let verified = super::work_package_governance::verify_principal_token_read_only_tx(
        &mut tx, company_id, &token,
    )
    .await
    .map_err(|error| super::db_err("presented principal verification", error))?;
    tx.commit()
        .await
        .map_err(|error| super::db_err("presented principal commit", error))?;
    if verified.is_none() {
        return Err(refusal(
            StatusCode::UNAUTHORIZED,
            "principal_token_invalid",
            "invalid, expired, revoked, or inactive principal token",
        ));
    }
    Ok(next.run(request).await)
}
