//! `POST /api/company/companies/:company_id/commands/dispatch`
//!
//! The single HTTP entry to the typed operational command plane. The MCP
//! server, SDKs, and the ACP broker reach the command runner through this
//! route; sandboxed workers reach it through the `company_os_command` tool.
//! Admission is handler-owned: the mutation lock and principal revalidation
//! run in one short transaction, the command runs with the pool released, and
//! the governed receipt is recorded in a second transaction.

use axum::extract::{Extension, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::post;
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use super::command_dispatch::{
    GOVERNED_RECEIPT_ACTION, GOVERNED_RECEIPT_SUBJECT_TYPE, HostDispatchRequest,
    dispatch_governed_command, dispatch_response, governed_receipt_payload, http_status_for,
    validate_args, validate_operation, validate_surface,
};
use super::{bad_request, db_err, no_db};
use crate::console::ConsoleState;

pub(crate) fn router() -> Router<ConsoleState> {
    Router::new().route(
        "/api/company/companies/:company_id/commands/dispatch",
        post(dispatch_command),
    )
}

#[derive(Debug, Deserialize)]
struct DispatchCommandBody {
    operation: String,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    idempotency_key: Option<String>,
    /// A reference to a `company_approval_requests` row. The command ledger
    /// decides whether it is live authority for this exact command input.
    #[serde(default)]
    approval_id: Option<Uuid>,
    #[serde(default)]
    task_id: Option<Uuid>,
    #[serde(default)]
    run_id: Option<Uuid>,
    /// Provenance label (`mcp`, `sdk`, `acp`, `worker`, ...). Not authority.
    #[serde(default)]
    surface: Option<String>,
}

async fn dispatch_command(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<DispatchCommandBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    admission.require_company(company_id)?;
    let operation = validate_operation(&body.operation).map_err(|error| bad_request(&error))?;
    validate_args(&body.args).map_err(|error| bad_request(&error))?;
    let surface = validate_surface(body.surface.as_deref()).map_err(|error| bad_request(&error))?;
    let idempotency_key = body
        .idempotency_key
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);

    // Admission transaction: lock, revalidate, release. The command itself
    // must not run while a pooled connection and the authority lock are held.
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| db_err("command dispatch admission", error))?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TOOLS,
    )
    .await?;
    // The tuple wrapper delegates to the same envelope revalidation and returns
    // exactly the two values this handler uses. Taking it directly keeps the
    // handler-owned revalidation visible to the mutation-auth inventory gate,
    // which credits this name.
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TOOLS,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| db_err("command dispatch admission commit", error))?;

    let result = dispatch_governed_command(
        pool.clone(),
        HostDispatchRequest {
            company_id,
            actor: actor.clone(),
            surface: surface.clone(),
            operation,
            args: body.args,
            idempotency_key,
            approval_reference: body.approval_id,
            task_id: body.task_id,
            run_id: body.run_id,
        },
    )
    .await
    .map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({
                "error": "command_dispatch_failed",
                "message": format!("{error:#}"),
            })),
        )
    })?;

    // Receipt transaction: the command ledger already holds the immutable
    // command receipt; the governed ledger records that this principal caused
    // it, so `why`/`timeline` can attribute the execution.
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| db_err("command dispatch receipt", error))?;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        GOVERNED_RECEIPT_ACTION,
        GOVERNED_RECEIPT_SUBJECT_TYPE,
        &result.receipt.execution_id.to_string(),
        governed_receipt_payload(&surface, &result),
        &governance,
    )
    .await
    .map_err(|(status, body)| {
        let mut body = body.0;
        body["command_receipt_execution_id"] = json!(result.receipt.execution_id);
        body["note"] = json!(
            "the command ledger receipt was recorded; the governed attribution receipt was not"
        );
        (status, Json(body))
    })?;
    tx.commit()
        .await
        .map_err(|error| db_err("command dispatch receipt commit", error))?;

    Ok((
        http_status_for(result.receipt.status),
        Json(dispatch_response(company_id, &result)),
    ))
}
