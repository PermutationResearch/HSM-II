//! Provider-neutral execution seam for Company OS integrations.
//!
//! Discovery and catalog records describe what an integration can do. This
//! module owns the smaller contract that turns a reviewed catalog entry into a
//! governed execution request. Concrete adapters (currently OpenAPI HTTP and
//! remote MCP through the local Executor) remain behind this seam.
//!
//! The request deliberately contains no model or inference-provider fields.
//! Models/runtimes may choose to call Company OS, but they do not own the
//! integration capability or its authority. Credentials are represented only
//! by a provider/account reference; adapters resolve or use them just in time.

use axum::{
    http::{HeaderMap, StatusCode},
    Json,
};
use serde::Serialize;
use serde_json::{json, Value};
use sqlx::types::Json as SqlxJson;
use uuid::Uuid;

use super::governed_effect::{canonical_digest, PreparedGovernedEffect};
use super::http_api::VerifiedMutationAdmission;

/// Versioned wire/evidence contract for an integration execution request.
pub(crate) const EXECUTOR_REQUEST_SCHEMA: &str = "hsm.company_os.integration_executor_request.v1";
/// Versioned response contract returned by concrete Executor adapters.
pub(crate) const EXECUTOR_RESPONSE_SCHEMA: &str = "hsm.company_os.integration_executor_response.v1";
/// A response/evidence bound shared by Company OS integration adapters.
pub(crate) const MAX_EXECUTOR_RESULT_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone, Debug, Serialize)]
pub(crate) struct ExecutorRequest {
    pub schema: &'static str,
    pub execution_id: Uuid,
    pub company_id: Uuid,
    pub principal: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    pub provider_key: String,
    pub tool_key: String,
    pub source_kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_ref: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub credential_ref: Option<String>,
    pub effect_class: String,
    pub args_digest: String,
    pub input_digest: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub idempotency_key: Option<String>,
    pub adapter: String,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct ExecutorResponse {
    pub schema: &'static str,
    pub execution_id: Uuid,
    pub status: String,
    pub request: ExecutorRequest,
    pub result: Option<Value>,
    pub evidence: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

pub(crate) type HttpError = (StatusCode, Json<Value>);

/// Catalog source kinds whose live calls must pass through this seam.
pub(crate) fn is_executor_source_kind(source_kind: &str) -> bool {
    matches!(
        source_kind.trim().to_ascii_lowercase().as_str(),
        "openapi" | "openapi_http" | "executor_mcp" | "mcp" | "registry_mcp"
    )
}

/// Return the effect hint used while preparing the immutable Company OS claim.
/// OpenAPI derives its final effect from the operation method in the catalog;
/// Executor-managed MCP sources default to an external mutation unless their
/// catalog explicitly marks them read-only.
pub(crate) fn effect_hint_for_source(source_kind: &str) -> &'static str {
    if source_kind.trim().eq_ignore_ascii_case("registry_mcp") {
        "registry_mcp_auto"
    } else if matches!(
        source_kind.trim().to_ascii_lowercase().as_str(),
        "openapi" | "openapi_http"
    ) {
        "openapi_auto"
    } else {
        "external_mutation"
    }
}

pub(crate) fn requested_idempotency_key(flow: &Value, args: &Value) -> Option<String> {
    flow.get("idempotency_key")
        .and_then(Value::as_str)
        .or_else(|| args.get("idempotency_key").and_then(Value::as_str))
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

/// Build the public, secret-free request contract from the immutable prepared
/// effect. Raw arguments intentionally do not appear in this record.
pub(crate) fn build_request(
    prepared: &PreparedGovernedEffect,
    args: &Value,
    flow: &Value,
    adapter: &str,
) -> ExecutorRequest {
    let source_kind = meta_string(&prepared.catalog_meta, &["source_kind"])
        .unwrap_or_else(|| "unknown".to_string());
    let provider_key = meta_string(
        &prepared.catalog_meta,
        &[
            "provider_key",
            "provider",
            "credential_key",
            "connector_name",
            "source_name",
            "namespace",
        ],
    )
    .unwrap_or_else(|| "unknown".to_string());
    let source_ref = meta_string(
        &prepared.catalog_meta,
        &[
            "source_ref",
            "source_id",
            "connector_name",
            "source_name",
            "namespace",
        ],
    );
    let credential_ref = meta_string(
        &prepared.catalog_meta,
        &["credential_key", "credential_provider_key", "account_ref"],
    );

    ExecutorRequest {
        schema: EXECUTOR_REQUEST_SCHEMA,
        execution_id: prepared.execution_id,
        company_id: prepared.company_id,
        principal: prepared.actor.clone(),
        task_id: flow_identity_value(flow, "task_id"),
        run_id: flow_identity_value(flow, "run_id"),
        provider_key,
        tool_key: prepared.tool_key.clone(),
        source_kind,
        source_ref,
        credential_ref,
        effect_class: prepared.effect_class.clone(),
        args_digest: canonical_digest(args),
        input_digest: prepared.input_digest.clone(),
        idempotency_key: requested_idempotency_key(flow, args),
        adapter: adapter.to_string(),
    }
}

pub(crate) fn response_value(
    request: &ExecutorRequest,
    status: &str,
    result: Option<Value>,
    evidence: Value,
    error: Option<String>,
) -> Value {
    serde_json::to_value(ExecutorResponse {
        schema: EXECUTOR_RESPONSE_SCHEMA,
        execution_id: request.execution_id,
        status: status.to_string(),
        request: request.clone(),
        result,
        evidence,
        error,
    })
    .unwrap_or_else(|_| {
        json!({
            "schema": EXECUTOR_RESPONSE_SCHEMA,
            "execution_id": request.execution_id,
            "status": "error",
            "error": "executor response serialization failed"
        })
    })
}

/// Enforce the shared bounded-result contract before a result is persisted or
/// returned. Network adapters also cap the raw response body before parsing.
pub(crate) fn ensure_bounded_result(value: &Value) -> Result<(), String> {
    let bytes = serde_json::to_vec(value).map_err(|error| error.to_string())?;
    if bytes.len() > MAX_EXECUTOR_RESULT_BYTES {
        return Err(format!(
            "executor result exceeds {} bytes",
            MAX_EXECUTOR_RESULT_BYTES
        ));
    }
    Ok(())
}

/// Govern and dispatch a catalog-backed integration call through one seam.
/// The adapter owns provider transport; Company OS owns identity, policy,
/// idempotency, immutable intent, receipts, and the bounded public result.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn execute_catalog_tool(
    pool: &sqlx::PgPool,
    headers: &HeaderMap,
    admission: &VerifiedMutationAdmission,
    company_id: Uuid,
    tool_key: &str,
    args: Value,
    mut flow: Value,
    source_kind_hint: Option<&str>,
    required_scope: &str,
) -> Result<(StatusCode, Json<Value>), HttpError> {
    if !flow.is_object() {
        flow = json!({ "caller_flow": flow });
    }
    let source_kind_hint = source_kind_hint.unwrap_or("executor_mcp");
    let requested_key = requested_idempotency_key(&flow, &args);
    let prepared = super::governed_effect::prepare_catalog_effect(
        pool,
        headers,
        admission,
        company_id,
        tool_key,
        &args,
        &flow,
        required_scope,
        effect_hint_for_source(source_kind_hint),
        "integration_executor_auto",
        requested_key.as_deref(),
    )
    .await?;
    verify_prepared_dispatch(pool, &prepared, company_id, &args).await?;

    let source_kind = meta_string(&prepared.catalog_meta, &["source_kind"])
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    if !is_executor_source_kind(&source_kind) {
        let message = format!(
            "catalog source kind `{source_kind}` has no Executor adapter; integration calls are refused"
        );
        reject_prepared_effect(pool, &prepared, &message).await?;
        return Err((
            StatusCode::NOT_IMPLEMENTED,
            Json(json!({ "error": message, "code": "executor_adapter_unavailable" })),
        ));
    }

    if matches!(
        source_kind.as_str(),
        "executor_mcp" | "mcp" | "registry_mcp"
    ) && prepared.effect_class == "external_mutation"
        && requested_key.is_none()
    {
        let message = "idempotency_key is required for mutating Executor calls";
        reject_prepared_effect(pool, &prepared, message).await?;
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": message, "code": "idempotency_key_required" })),
        ));
    }

    let adapter = match source_kind.as_str() {
        "openapi" | "openapi_http" => "openapi_http",
        "registry_mcp" => "registry_mcp",
        _ => "executor_mcp",
    };
    let request = build_request(&prepared, &args, &flow, adapter);
    flow = attach_request(flow, &request);
    persist_request_metadata(pool, &prepared, &request).await?;

    match source_kind.as_str() {
        "openapi" | "openapi_http" => {
            super::openapi_connector::execute_prepared_governed_http_tool(
                pool, &prepared, args, flow, &request,
            )
            .await
        }
        "executor_mcp" | "mcp" => {
            super::executor_bridge::execute_prepared_mcp_tool(pool, &prepared, args, flow, &request)
                .await
        }
        "registry_mcp" => {
            super::mcp_registry::execute_prepared_registry_tool(
                pool, &prepared, args, flow, &request,
            )
            .await
        }
        _ => unreachable!("source kind checked above"),
    }
}

fn attach_request(mut flow: Value, request: &ExecutorRequest) -> Value {
    let request = serde_json::to_value(request).unwrap_or_else(|_| {
        json!({
            "schema": EXECUTOR_REQUEST_SCHEMA,
            "status": "serialization_failed"
        })
    });
    if let Some(object) = flow.as_object_mut() {
        object.insert("executor".to_string(), request);
    }
    flow
}

async fn persist_request_metadata(
    pool: &sqlx::PgPool,
    prepared: &PreparedGovernedEffect,
    request: &ExecutorRequest,
) -> Result<(), HttpError> {
    let executor = serde_json::to_value(request).unwrap_or_else(|_| {
        json!({
            "schema": EXECUTOR_REQUEST_SCHEMA,
            "status": "serialization_failed"
        })
    });
    let updated = match sqlx::query(
        "UPDATE company_tool_executions SET flow=flow || $2::jsonb, updated_at=NOW() WHERE id=$1 AND company_id=$3 AND status='running'",
    )
    .bind(prepared.execution_id)
    .bind(SqlxJson(json!({ "executor": executor })))
    .bind(prepared.company_id)
    .execute(pool)
    .await
    {
        Ok(updated) => updated,
        Err(error) => {
            let failure = super::db_err("executor request metadata", error);
            if let Err(settlement) =
                reject_prepared_effect(pool, prepared, "executor request metadata persistence failed")
                    .await
            {
                tracing::warn!(
                    execution_id = %prepared.execution_id,
                    error = ?settlement,
                    "Executor request metadata refusal settlement failed"
                );
                return Err(settlement);
            }
            return Err(failure);
        }
    };
    if updated.rows_affected() != 1 {
        let failure = (
            StatusCode::CONFLICT,
            Json(json!({ "error": "prepared Executor effect changed before dispatch" })),
        );
        return match reject_prepared_effect(
            pool,
            prepared,
            "prepared Executor effect changed before dispatch",
        )
        .await
        {
            Ok(()) => Err(failure),
            Err(settlement) => Err(settlement),
        };
    }
    Ok(())
}

/// Verify the immutable claim immediately before adapter dispatch. A mismatch
/// is a refusal, not a server error: settle the prepared execution and append
/// its receipt before returning the original conflict to the caller.
async fn verify_prepared_dispatch(
    pool: &sqlx::PgPool,
    prepared: &PreparedGovernedEffect,
    company_id: Uuid,
    args: &Value,
) -> Result<(), HttpError> {
    match prepared.verify_dispatch(company_id, args) {
        Ok(()) => Ok(()),
        Err((status, body)) => {
            let reason = body
                .0
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("governed tool dispatch binding changed after preparation")
                .to_string();
            reject_prepared_effect(pool, prepared, &reason).await?;
            Err((status, body))
        }
    }
}

/// Settle a prepared effect when no concrete adapter can dispatch it. This is
/// intentionally a receipt-bearing refusal rather than a silent HTTP error.
pub(crate) async fn reject_prepared_effect(
    pool: &sqlx::PgPool,
    prepared: &PreparedGovernedEffect,
    message: &str,
) -> Result<(), HttpError> {
    let message = super::work_package_governance::redact_secret_text(message);
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| super::db_err("executor effect rejection", error))?;
    let updated = sqlx::query(
        r#"UPDATE company_tool_executions
              SET status='error', error=$2,
                  flow=jsonb_set(flow,'{governed_effect,state}',to_jsonb('failed'::text),true),
                  updated_at=NOW()
            WHERE id=$1 AND company_id=$3 AND status='running'"#,
    )
    .bind(prepared.execution_id)
    .bind(&message)
    .bind(prepared.company_id)
    .execute(&mut *tx)
    .await
    .map_err(|error| super::db_err("executor effect rejection", error))?;
    if updated.rows_affected() != 1 {
        return Err((
            StatusCode::CONFLICT,
            Json(
                json!({ "error": "prepared Executor effect changed before rejection settlement" }),
            ),
        ));
    }
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        prepared.company_id,
        &prepared.actor,
        "authored_tool_effect_rejected",
        "tool_execution",
        &prepared.execution_id.to_string(),
        json!({
            "tool_key": prepared.tool_key,
            "settlement_state": "failed",
            "dispatch_attempted": false,
            "reason": message,
            "executor_contract": EXECUTOR_REQUEST_SCHEMA,
        }),
        &prepared.governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| super::db_err("executor effect rejection commit", error))?;
    Ok(())
}

fn meta_string(meta: &Value, keys: &[&str]) -> Option<String> {
    keys.iter()
        .filter_map(|key| meta.get(*key).and_then(Value::as_str))
        .map(str::trim)
        .find(|value| !value.is_empty())
        .map(str::to_owned)
}

fn flow_identity_value(flow: &Value, key: &str) -> Option<String> {
    [
        flow,
        flow.get("identity").unwrap_or(&Value::Null),
        flow.get("context").unwrap_or(&Value::Null),
    ]
    .iter()
    .filter_map(|value| value.get(key).and_then(Value::as_str))
    .map(str::trim)
    .find(|value| !value.is_empty())
    .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prepared(meta: Value) -> PreparedGovernedEffect {
        let company_id = Uuid::from_u128(11);
        let args = json!({ "invoice": "inv-1" });
        let catalog_digest = "sha256:catalog".to_string();
        let descriptor_digest = "sha256:descriptor".to_string();
        let input_digest = canonical_digest(&json!({
            "company_id": company_id,
            "tool_key": "stripe_post_refund",
            "args": args,
            "effect_class": "external_mutation",
            "catalog_digest": catalog_digest,
            "descriptor_digest": descriptor_digest,
        }));
        PreparedGovernedEffect {
            execution_id: Uuid::from_u128(12),
            company_id,
            actor: "operator".to_string(),
            governance: json!({ "identity": { "actor": "operator" } }),
            tool_key: "stripe_post_refund".to_string(),
            catalog_meta: meta,
            effect_class: "external_mutation".to_string(),
            input_digest,
            catalog_digest: "sha256:catalog".to_string(),
            descriptor_digest: "sha256:descriptor".to_string(),
        }
    }

    #[test]
    fn request_contract_carries_company_execution_identity_without_model_fields() {
        let request = build_request(
            &prepared(json!({
                "source_kind": "executor_mcp",
                "provider_key": "stripe",
                "namespace": "stripe",
                "credential_key": "stripe_primary"
            })),
            &json!({ "amount": 10 }),
            &json!({ "task_id": "task-1", "run_id": "run-1" }),
            "executor_mcp",
        );
        let value = serde_json::to_value(&request).unwrap();
        assert_eq!(request.schema, EXECUTOR_REQUEST_SCHEMA);
        assert_eq!(request.company_id, Uuid::from_u128(11));
        assert_eq!(request.principal, "operator");
        assert_eq!(request.task_id.as_deref(), Some("task-1"));
        assert_eq!(request.run_id.as_deref(), Some("run-1"));
        assert_eq!(request.provider_key, "stripe");
        assert_eq!(request.credential_ref.as_deref(), Some("stripe_primary"));
        assert!(value.get("model").is_none());
        assert!(value.get("llm").is_none());
        assert!(value.get("arguments").is_none());
    }

    #[test]
    fn explicit_flow_idempotency_wins_over_argument_telemetry() {
        let flow = json!({ "idempotency_key": "flow-key" });
        let args = json!({ "idempotency_key": "argument-key" });
        assert_eq!(
            requested_idempotency_key(&flow, &args).as_deref(),
            Some("flow-key")
        );
    }

    #[test]
    fn executor_result_bound_is_enforced_before_persistence() {
        let value = json!({ "body": "x".repeat(MAX_EXECUTOR_RESULT_BYTES) });
        assert!(ensure_bounded_result(&value).is_err());
        assert!(ensure_bounded_result(&json!({ "ok": true })).is_ok());
    }

    #[test]
    fn only_supported_external_sources_enter_the_executor_lane() {
        assert!(is_executor_source_kind("openapi_http"));
        assert!(is_executor_source_kind("executor_mcp"));
        assert!(is_executor_source_kind("mcp"));
        assert!(!is_executor_source_kind("custom"));
        assert_eq!(effect_hint_for_source("openapi_http"), "openapi_auto");
        assert_eq!(effect_hint_for_source("executor_mcp"), "external_mutation");
    }
}
