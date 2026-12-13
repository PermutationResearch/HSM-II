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
use sqlx::{types::Json as SqlxJson, PgPool};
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
    /// Exact bot/run lease binding. These are optional on the wire only so
    /// non-worker compatibility callers serialize cleanly; Executor dispatch
    /// fails closed unless all three are present and valid UUIDs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub company_agent_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dispatch_generation: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lease_id: Option<String>,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum IntegrationAdapter {
    ExecutorMcp,
    RegistryMcp,
    OpenApiHttp,
}

impl IntegrationAdapter {
    fn result_too_large_code(self) -> &'static str {
        match self {
            Self::RegistryMcp => "mcp_result_too_large",
            Self::ExecutorMcp | Self::OpenApiHttp => "executor_result_too_large",
        }
    }

    fn terminal_label(self) -> &'static str {
        match self {
            Self::ExecutorMcp => "Executor MCP terminal",
            Self::RegistryMcp => "registry MCP terminal",
            Self::OpenApiHttp => "OpenAPI terminal",
        }
    }

    fn conflict_message(self) -> &'static str {
        match self {
            Self::ExecutorMcp => "prepared Executor effect changed before settlement",
            Self::RegistryMcp => "prepared registry MCP effect changed before settlement",
            Self::OpenApiHttp => "prepared OpenAPI effect changed before settlement",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OpenApiDisposition {
    Confirmed,
    Accepted,
    Rejected,
    Unconfirmed,
}

pub(super) fn lookup_can_confirm(body: &Value, state: &str) -> bool {
    // A catalog can map provider-specific terminal states. Explicit rejection
    // or pending signals still take precedence over that mapping.
    [body, &json!({"state":state})].iter().all(|value| {
        OpenApiDisposition::classify(value, 200, "GET", false) == OpenApiDisposition::Confirmed
    })
}

impl OpenApiDisposition {
    fn classify(body: &Value, code: u16, method: &str, slack: bool) -> Self {
        if !(200..300).contains(&code) {
            // A timeout or upstream failure can follow a successful side effect.
            return Self::Unconfirmed;
        }
        let states = ["status", "state"].map(|key| {
            body[key]
                .as_str()
                .unwrap_or_default()
                .trim()
                .to_ascii_lowercase()
        });
        let has_state =
            |values: &[&str]| states.iter().any(|state| values.contains(&state.as_str()));
        if body["ok"] == false
            || body["success"] == false
            || body["error"].as_str().is_some_and(|s| !s.is_empty())
            || body["error"].is_object()
            || body["errors"]
                .as_array()
                .is_some_and(|errors| !errors.is_empty())
            || body["error"] == true
            || has_state(&[
                "rejected",
                "failed",
                "error",
                "denied",
                "cancelled",
                "canceled",
            ])
        {
            return Self::Rejected;
        }
        if code == 202
            || body["pending"] == true
            || body["completed"] == false
            || body["confirmed"] == false
            || has_state(&[
                "pending",
                "submitted",
                "queued",
                "accepted",
                "processing",
                "running",
                "in_progress",
            ])
        {
            return Self::Accepted;
        }
        if slack && body["ok"] != true {
            return Self::Unconfirmed;
        }
        // An arbitrary 2xx response or job ID is only a transport acknowledgement.
        if method == "GET"
            || body["completed"] == true
            || body["confirmed"] == true
            || has_state(&[
                "completed",
                "confirmed",
                "committed",
                "succeeded",
                "delivered",
            ])
            || (slack && body["ts"].is_string() && body["channel"].is_string())
        {
            Self::Confirmed
        } else {
            Self::Unconfirmed
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Confirmed => "confirmed",
            Self::Accepted => "accepted",
            Self::Rejected => "rejected",
            Self::Unconfirmed => "unconfirmed",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReceiptProfile {
    AdapterTerminal,
    OpenApiResponse(OpenApiDisposition),
    OpenApiFailure,
}

#[derive(Clone, Debug)]
enum PublicResponseShape {
    StandardSuccess,
    ExecutorFailure {
        error: String,
    },
    RegistryFailure {
        error: &'static str,
        include_result: bool,
    },
    OpenApiResponse {
        http_status: u16,
    },
    ErrorOnly {
        error: String,
    },
    ResultTooLarge {
        error: String,
        code: &'static str,
    },
}

/// Provider-neutral facts required to settle one dispatched integration.
/// Concrete adapters translate their protocol into this closed model and do
/// not own Company OS terminal state, receipts, or public response assembly.
#[derive(Clone, Debug)]
pub(crate) struct TerminalOutcome {
    adapter: IntegrationAdapter,
    status: &'static str,
    result: Option<Value>,
    error: Option<String>,
    response_evidence: Value,
    flow_path: &'static str,
    flow_value: Value,
    receipt_profile: ReceiptProfile,
    response_status: StatusCode,
    return_as_error: bool,
    public_shape: PublicResponseShape,
}

impl TerminalOutcome {
    pub(crate) fn executor_success(result: Value, http_status: u16, remote_tool: String) -> Self {
        let evidence = json!({
            "adapter": "executor_mcp",
            "remote_tool": remote_tool,
            "http_status": http_status,
            "dispatch_attempted": true,
        });
        Self::adapter_terminal(
            IntegrationAdapter::ExecutorMcp,
            true,
            Some(result),
            None,
            evidence.clone(),
            evidence,
            StatusCode::CREATED,
            false,
            PublicResponseShape::StandardSuccess,
        )
    }

    pub(crate) fn executor_failure(
        result: Option<Value>,
        error: impl Into<String>,
        http_status: Option<u16>,
        response_evidence: Value,
        response_status: StatusCode,
    ) -> Self {
        let error = error.into();
        Self::adapter_terminal(
            IntegrationAdapter::ExecutorMcp,
            false,
            result,
            Some(error.clone()),
            json!({
                "adapter": "executor_mcp",
                "http_status": http_status,
                "dispatch_attempted": true,
            }),
            response_evidence,
            response_status,
            true,
            PublicResponseShape::ExecutorFailure { error },
        )
    }

    pub(crate) fn registry_transport_failure(error: impl Into<String>) -> Self {
        let error = error.into();
        Self::adapter_terminal(
            IntegrationAdapter::RegistryMcp,
            false,
            None,
            Some(error),
            json!({"adapter":"registry_mcp","dispatch_attempted":true}),
            json!({"adapter":"registry_mcp","dispatch_attempted":true}),
            StatusCode::BAD_GATEWAY,
            true,
            PublicResponseShape::RegistryFailure {
                error: "registry MCP transport failed",
                include_result: false,
            },
        )
    }

    pub(crate) fn registry_result(result: Value, error: Option<String>) -> Self {
        let succeeded = error.is_none();
        Self::adapter_terminal(
            IntegrationAdapter::RegistryMcp,
            succeeded,
            Some(result),
            error,
            json!({"adapter":"registry_mcp","dispatch_attempted":true}),
            json!({"adapter":"registry_mcp","dispatch_attempted":true}),
            if succeeded {
                StatusCode::CREATED
            } else {
                StatusCode::BAD_GATEWAY
            },
            !succeeded,
            if succeeded {
                PublicResponseShape::StandardSuccess
            } else {
                PublicResponseShape::RegistryFailure {
                    error: "registry MCP tool reported an error",
                    include_result: true,
                }
            },
        )
    }

    pub(crate) fn openapi_response(
        result: Value,
        http_status: u16,
        method: &str,
        slack: bool,
    ) -> Self {
        let disposition = OpenApiDisposition::classify(&result, http_status, method, slack);
        let succeeded = disposition == OpenApiDisposition::Confirmed;
        let error = (!succeeded).then(|| {
            format!(
                "HTTP {http_status}: provider outcome {}",
                disposition.label()
            )
        });
        Self {
            adapter: IntegrationAdapter::OpenApiHttp,
            status: if succeeded { "success" } else { "error" },
            result: Some(result),
            error,
            response_evidence: json!({
                "adapter":"openapi_http",
                "sandbox":"outbound_http",
                "http_status":http_status,
                "provider_disposition":disposition.label(),
            }),
            flow_path: "{http_status}",
            flow_value: json!(http_status),
            receipt_profile: ReceiptProfile::OpenApiResponse(disposition),
            response_status: match disposition {
                OpenApiDisposition::Confirmed => StatusCode::CREATED,
                OpenApiDisposition::Accepted => StatusCode::ACCEPTED,
                _ => StatusCode::BAD_GATEWAY,
            },
            return_as_error: false,
            public_shape: PublicResponseShape::OpenApiResponse { http_status },
        }
    }

    pub(crate) fn confirmed(&self) -> bool {
        self.status == "success"
    }

    fn settlement(&self, effect_class: &str) -> &'static str {
        if self.receipt_profile == ReceiptProfile::OpenApiResponse(OpenApiDisposition::Rejected) {
            return "failed";
        }
        super::governed_effect::settlement_state(effect_class, self.confirmed())
    }

    pub(crate) fn openapi_failure(error: impl Into<String>) -> Self {
        let error = error.into();
        Self {
            adapter: IntegrationAdapter::OpenApiHttp,
            status: "error",
            result: None,
            error: Some(error.clone()),
            response_evidence: json!({
                "adapter":"openapi_http",
                "sandbox":"outbound_http",
                "dispatch_attempted":true,
            }),
            flow_path: "{governed_effect,state}",
            flow_value: json!("failed"),
            receipt_profile: ReceiptProfile::OpenApiFailure,
            response_status: StatusCode::BAD_GATEWAY,
            return_as_error: true,
            public_shape: PublicResponseShape::ErrorOnly { error },
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn adapter_terminal(
        adapter: IntegrationAdapter,
        succeeded: bool,
        result: Option<Value>,
        error: Option<String>,
        mut stored_evidence: Value,
        mut response_evidence: Value,
        response_status: StatusCode,
        return_as_error: bool,
        public_shape: PublicResponseShape,
    ) -> Self {
        let settlement_state = if succeeded { "committed" } else { "failed" };
        if let Some(object) = stored_evidence.as_object_mut() {
            object.insert("settlement_state".to_string(), json!(settlement_state));
        }
        if adapter == IntegrationAdapter::ExecutorMcp {
            if let Some(object) = response_evidence.as_object_mut() {
                object.insert("settlement_state".to_string(), json!(settlement_state));
            }
        }
        Self {
            adapter,
            status: if succeeded { "success" } else { "error" },
            result,
            error,
            response_evidence,
            flow_path: "{executor,dispatch}",
            flow_value: stored_evidence,
            receipt_profile: ReceiptProfile::AdapterTerminal,
            response_status,
            return_as_error,
            public_shape,
        }
    }
}

#[derive(Debug, Serialize, sqlx::FromRow)]
struct IntegrationExecutionRow {
    id: Uuid,
    company_id: Uuid,
    tool_key: String,
    status: String,
    args: SqlxJson<Value>,
    flow: SqlxJson<Value>,
    result: Option<SqlxJson<Value>>,
    error: Option<String>,
    resume_token: Option<String>,
    resumed_from: Option<Uuid>,
    created_at: String,
    updated_at: String,
}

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
        company_agent_id: flow_identity_value(flow, "company_agent_id")
            .or_else(|| flow_identity_value(flow, "agent_id")),
        dispatch_generation: flow_identity_value(flow, "dispatch_generation")
            .or_else(|| flow_identity_value(flow, "run_generation")),
        lease_id: flow_identity_value(flow, "lease_id"),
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

fn enforce_terminal_result_bound(outcome: &mut TerminalOutcome, result: &mut Option<Value>) {
    let Some(value) = result.as_ref() else {
        return;
    };
    let Err(message) = ensure_bounded_result(value) else {
        return;
    };

    let code = outcome.adapter.result_too_large_code();
    *result = None;
    outcome.status = "error";
    outcome.error = Some(message.clone());
    outcome.response_status = StatusCode::BAD_GATEWAY;
    outcome.return_as_error = true;
    outcome.public_shape = PublicResponseShape::ResultTooLarge {
        error: message,
        code,
    };
    if outcome.adapter == IntegrationAdapter::OpenApiHttp {
        outcome.flow_path = "{governed_effect,state}";
        outcome.flow_value = json!("failed");
        outcome.receipt_profile = ReceiptProfile::OpenApiFailure;
    }
}

/// Settle a dispatched integration through the single Company OS terminal
/// seam. Adapter-specific protocol facts enter as a closed `TerminalOutcome`;
/// state fencing, redaction, result bounds, receipts, and public response
/// assembly stay local to this module.
pub(crate) async fn settle_terminal(
    pool: &sqlx::PgPool,
    prepared: &PreparedGovernedEffect,
    request: &ExecutorRequest,
    mut outcome: TerminalOutcome,
) -> Result<(StatusCode, Json<Value>), HttpError> {
    let mut result = outcome
        .result
        .take()
        .map(|value| super::work_package_governance::redact_value(&value));
    enforce_terminal_result_bound(&mut outcome, &mut result);
    let error = outcome
        .error
        .take()
        .map(|message| super::work_package_governance::redact_secret_text(&message));
    let settlement_state = outcome.settlement(&prepared.effect_class);
    set_json_field(
        &mut outcome.flow_value,
        "settlement_state",
        json!(settlement_state),
    );
    if outcome.flow_path == "{governed_effect,state}" {
        outcome.flow_value = json!(settlement_state);
    }
    if matches!(
        outcome.adapter,
        IntegrationAdapter::ExecutorMcp | IntegrationAdapter::OpenApiHttp
    ) {
        set_json_field(
            &mut outcome.response_evidence,
            "settlement_state",
            json!(settlement_state),
        );
    }

    let mut tx = pool
        .begin()
        .await
        .map_err(|error| super::db_err(outcome.adapter.terminal_label(), error))?;
    let execution = sqlx::query_as::<_, IntegrationExecutionRow>(
        r#"UPDATE company_tool_executions
              SET status=$2, result=$3, error=$4,
                  flow=jsonb_set(
                      jsonb_set(flow,$5::text[],$6::jsonb,true),
                      '{governed_effect,state}',to_jsonb($7::text),true
                  ), updated_at=NOW()
            WHERE id=$1 AND company_id=$8 AND status='running'
            RETURNING id, company_id, tool_key, status, args, flow, result, error,
                      resume_token, resumed_from, created_at::text, updated_at::text"#,
    )
    .bind(prepared.execution_id)
    .bind(outcome.status)
    .bind(result.clone().map(SqlxJson))
    .bind(error.clone())
    .bind(outcome.flow_path)
    .bind(SqlxJson(outcome.flow_value.clone()))
    .bind(settlement_state)
    .bind(prepared.company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| super::db_err(outcome.adapter.terminal_label(), error))?
    .ok_or_else(|| {
        (
            StatusCode::CONFLICT,
            Json(json!({"error":outcome.adapter.conflict_message()})),
        )
    })?;

    let (receipt_action, mut receipt_evidence) = receipt_contract(
        prepared,
        request,
        &outcome,
        error.as_deref(),
        settlement_state,
    );
    let lineage = super::governed_effect::receipt_lineage(
        prepared.execution_id,
        &execution.flow.0,
        &canonical_digest(result.as_ref().unwrap_or(&Value::Null)),
    );
    receipt_evidence["lineage"] = lineage.clone();
    set_json_field(&mut outcome.response_evidence, "lineage", lineage);
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        prepared.company_id,
        &prepared.actor,
        receipt_action,
        "tool_execution",
        &prepared.execution_id.to_string(),
        receipt_evidence,
        &prepared.governance,
    )
    .await?;
    tx.commit().await.map_err(|error| {
        super::db_err(
            &format!("{} commit", outcome.adapter.terminal_label()),
            error,
        )
    })?;

    let execution = serde_json::to_value(execution).unwrap_or_else(|_| {
        json!({
            "id": prepared.execution_id,
            "company_id": prepared.company_id,
            "tool_key": prepared.tool_key,
            "status": outcome.status,
            "error": error,
        })
    });
    let executor_response = response_value(
        request,
        outcome.status,
        result.clone(),
        outcome.response_evidence.clone(),
        error.clone(),
    );
    let body =
        public_terminal_response(&outcome.public_shape, execution, result, executor_response);
    let response = (outcome.response_status, Json(body));
    if outcome.return_as_error {
        Err(response)
    } else {
        Ok(response)
    }
}

fn set_json_field(value: &mut Value, key: &str, field: Value) {
    if let Some(object) = value.as_object_mut() {
        object.insert(key.to_string(), field);
    }
}

fn receipt_contract(
    prepared: &PreparedGovernedEffect,
    request: &ExecutorRequest,
    outcome: &TerminalOutcome,
    error: Option<&str>,
    settlement_state: &str,
) -> (&'static str, Value) {
    match outcome.receipt_profile {
        ReceiptProfile::AdapterTerminal if outcome.adapter == IntegrationAdapter::ExecutorMcp => (
            if outcome.status == "success" {
                "authored_executor_mcp_tool_executed"
            } else {
                "authored_executor_mcp_tool_failed"
            },
            json!({
                "tool_key":prepared.tool_key,
                "status":outcome.status,
                "settlement_state":settlement_state,
                "executor_contract":request.schema,
                "executor_adapter":request.adapter,
                "provider_key":request.provider_key,
                "error":error,
            }),
        ),
        ReceiptProfile::AdapterTerminal => (
            if outcome.status == "success" {
                "authored_registry_mcp_tool_executed"
            } else {
                "authored_registry_mcp_tool_failed"
            },
            json!({
                "tool_key":prepared.tool_key,
                "status":outcome.status,
                "settlement_state":settlement_state,
                "executor_contract":request.schema,
                "adapter":"registry_mcp",
                "provider_key":request.provider_key,
                "error":error,
            }),
        ),
        ReceiptProfile::OpenApiResponse(disposition) => (
            match disposition {
                OpenApiDisposition::Confirmed => "authored_openapi_tool_executed",
                OpenApiDisposition::Accepted => "authored_openapi_tool_accepted",
                OpenApiDisposition::Rejected => "authored_openapi_tool_rejected",
                OpenApiDisposition::Unconfirmed => "authored_openapi_tool_unconfirmed",
            },
            json!({
                "provider_disposition":disposition.label(),
                "http_status":outcome.response_evidence["http_status"],
                "tool_key":prepared.tool_key,
                "status":outcome.status,
                "settlement_state":settlement_state,
                "executor_contract":request.schema,
                "executor_adapter":request.adapter,
                "provider_key":request.provider_key,
            }),
        ),
        ReceiptProfile::OpenApiFailure => (
            "authored_openapi_tool_failed",
            json!({
                "tool_key":prepared.tool_key,
                "error":error,
                "settlement_state":settlement_state,
            }),
        ),
    }
}

fn public_terminal_response(
    shape: &PublicResponseShape,
    execution: Value,
    result: Option<Value>,
    executor_response: Value,
) -> Value {
    match shape {
        PublicResponseShape::StandardSuccess => json!({
            "execution":execution,
            "result":result,
            "executor_response":executor_response,
        }),
        PublicResponseShape::ExecutorFailure { error } => json!({
            "error":super::work_package_governance::redact_secret_text(error),
            "execution":execution,
            "result":result,
            "executor_response":executor_response,
        }),
        PublicResponseShape::RegistryFailure {
            error,
            include_result,
        } => {
            if *include_result {
                json!({
                    "error":error,
                    "execution":execution,
                    "result":result,
                    "executor_response":executor_response,
                })
            } else {
                json!({
                    "error":error,
                    "execution":execution,
                    "executor_response":executor_response,
                })
            }
        }
        PublicResponseShape::OpenApiResponse { http_status } => json!({
            "execution":execution,
            "result":result,
            "sandbox":"outbound_http",
            "http_status":http_status,
            "executor_response":executor_response,
        }),
        PublicResponseShape::ErrorOnly { error } => {
            json!({"error":super::work_package_governance::redact_secret_text(error),
                "execution": execution, "executor_response":executor_response})
        }
        PublicResponseShape::ResultTooLarge { error, code } => json!({
            "execution":execution,
            "executor_response":executor_response,
            "error":super::work_package_governance::redact_secret_text(error),
            "code":code,
        }),
    }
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
    run_capability_grant: Option<Uuid>,
    source_kind_hint: Option<&str>,
    required_scope: &str,
) -> Result<(StatusCode, Json<Value>), HttpError> {
    if !flow.is_object() {
        flow = json!({ "caller_flow": flow });
    }
    let asserted_worker_lease = flow
        .as_object_mut()
        .and_then(|object| object.remove("_verified_worker_lease"))
        .and_then(|claims| {
            serde_json::from_value::<super::run_capability_grant::WorkerLeaseAssertion>(claims).ok()
        })
        .filter(|claims| {
            super::run_capability_grant::worker_lease_assertion_matches_company(claims, company_id)
        });
    let source_kind_hint = source_kind_hint.unwrap_or("executor_mcp");
    let requested_key = requested_idempotency_key(&flow, &args);
    // Review R10: the effect's run comes from verified evidence, never from
    // `flow.run_id`. An in-process worker lease (re-validated live) outranks
    // the HTTP lease assertion, mirroring the lease owner chosen below.
    let in_process_lease_run = match super::worker_environment_lease::current_context() {
        Some(context)
            if context.owner.company_id == company_id
                && context.validate_active().await.is_ok() =>
        {
            Some(context.owner.run_id)
        }
        _ => None,
    };
    let run_evidence = super::governed_effect::AuthenticatedRunEvidence {
        run_capability_grant,
        worker_lease: in_process_lease_run
            .or_else(|| asserted_worker_lease.as_ref().map(|claims| claims.run_id)),
    };
    let prepared = super::governed_effect::prepare_catalog_effect(
        pool,
        headers,
        admission,
        company_id,
        tool_key,
        &args,
        &flow,
        run_evidence,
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

    if is_executor_source_kind(&source_kind) {
        let owner = if let Some(lease_context) = super::worker_environment_lease::current_context()
        {
            if lease_context.owner.company_id != company_id
                || lease_context.validate_active().await.is_err()
            {
                None
            } else {
                Some(lease_context.owner)
            }
        } else {
            asserted_worker_lease.map(|claims| super::worker_environment_lease::LeaseOwner {
                company_id: claims.company_id,
                company_agent_id: claims.company_agent_id,
                task_id: claims.task_id,
                run_id: claims.run_id,
                dispatch_generation: claims.dispatch_generation,
                lease_id: Some(claims.lease_id),
            })
        };
        let Some(owner) = owner else {
            let message = "Executor tool is not admitted by this bot's active run lease";
            reject_prepared_effect(pool, &prepared, message).await?;
            return Err((
                StatusCode::FORBIDDEN,
                Json(json!({ "error": message, "code": "executor_lease_grant_required" })),
            ));
        };
        if !executor_tool_grant_is_active_for_owner(pool, &owner, tool_key).await? {
            let message = "Executor tool is not admitted by this bot's active run lease";
            reject_prepared_effect(pool, &prepared, message).await?;
            return Err((
                StatusCode::FORBIDDEN,
                Json(json!({ "error": message, "code": "executor_lease_grant_required" })),
            ));
        }
        flow = bind_trusted_lease_identity(flow, &owner);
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

/// Preserve the historical OpenAPI pre-dispatch refusal evidence while
/// keeping its terminal state and receipt ownership in this module.
pub(crate) async fn reject_prepared_openapi_effect(
    pool: &sqlx::PgPool,
    prepared: &PreparedGovernedEffect,
    message: &str,
) -> Result<(), HttpError> {
    let message = super::work_package_governance::redact_secret_text(message);
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| super::db_err("OpenAPI prepared-effect rejection", error))?;
    let updated = sqlx::query(
        r#"UPDATE company_tool_executions
              SET status='error',error=$2,
                  flow=jsonb_set(flow,'{governed_effect,state}',to_jsonb('failed'::text),true),
                  updated_at=NOW()
            WHERE id=$1 AND company_id=$3 AND status='running'"#,
    )
    .bind(prepared.execution_id)
    .bind(&message)
    .bind(prepared.company_id)
    .execute(&mut *tx)
    .await
    .map_err(|error| super::db_err("OpenAPI prepared-effect rejection", error))?;
    if updated.rows_affected() != 1 {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({"error":"prepared OpenAPI effect changed before rejection settlement"})),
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
            "tool_key":prepared.tool_key,
            "settlement_state":"failed",
            "dispatch_attempted":false,
            "reason":message,
        }),
        &prepared.governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| super::db_err("OpenAPI prepared-effect rejection commit", error))?;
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

async fn executor_tool_grant_is_active_for_owner(
    pool: &PgPool,
    owner: &super::worker_environment_lease::LeaseOwner,
    tool_key: &str,
) -> Result<bool, HttpError> {
    let Some(lease_id) = owner.lease_id else {
        return Ok(false);
    };
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, owner.company_id)
        .await
        .map_err(|error| super::db_err("Executor lease grant transaction", error))?;
    let allowed = sqlx::query_scalar::<_, bool>(
        r#"SELECT EXISTS (
               SELECT 1
                 FROM public.company_worker_environment_leases lease
                 JOIN public.company_worker_environment_lease_tool_grants grant_row
                   ON grant_row.company_id=lease.company_id AND grant_row.lease_id=lease.lease_id
                WHERE lease.company_id=$1 AND lease.company_agent_id=$2
                  AND lease.task_id=$3 AND lease.run_id=$4
                  AND lease.dispatch_generation=$5 AND lease.lease_id=$6
                  AND lease.state='active' AND grant_row.tool_key=$7
                  AND public.company_worker_environment_run_fence_active(
                      lease.company_id,lease.company_agent_id,lease.task_id,
                      lease.run_id,lease.dispatch_generation)
           )"#,
    )
    .bind(owner.company_id)
    .bind(owner.company_agent_id)
    .bind(owner.task_id)
    .bind(owner.run_id)
    .bind(owner.dispatch_generation)
    .bind(lease_id)
    .bind(tool_key)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| super::db_err("Executor active lease grant check", error))?;
    tx.commit()
        .await
        .map_err(|error| super::db_err("Executor lease grant commit", error))?;
    Ok(allowed)
}

fn bind_trusted_lease_identity(
    mut flow: Value,
    owner: &super::worker_environment_lease::LeaseOwner,
) -> Value {
    let object = flow
        .as_object_mut()
        .expect("executor flow is normalized before lease binding");
    object.insert("company_agent_id".into(), json!(owner.company_agent_id));
    object.insert("task_id".into(), json!(owner.task_id));
    object.insert("run_id".into(), json!(owner.run_id));
    object.insert(
        "dispatch_generation".into(),
        json!(owner.dispatch_generation),
    );
    object.insert("lease_id".into(), json!(owner.lease_id));
    flow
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
    fn executor_request_lease_identity_comes_from_trusted_worker_context() {
        let owner = super::super::worker_environment_lease::LeaseOwner {
            company_id: Uuid::from_u128(10),
            company_agent_id: Uuid::from_u128(11),
            task_id: Uuid::from_u128(12),
            run_id: Uuid::from_u128(13),
            dispatch_generation: Uuid::from_u128(14),
            lease_id: Some(Uuid::from_u128(15)),
        };
        let flow = bind_trusted_lease_identity(
            json!({
                "company_agent_id": Uuid::from_u128(90),
                "task_id": Uuid::from_u128(91),
                "run_id": Uuid::from_u128(92),
                "dispatch_generation": Uuid::from_u128(93),
                "lease_id": Uuid::from_u128(94),
            }),
            &owner,
        );
        let request = build_request(
            &prepared(json!({ "source_kind": "executor_mcp" })),
            &json!({}),
            &flow,
            "executor_mcp",
        );

        assert_eq!(
            request.company_agent_id.as_deref(),
            Some("00000000-0000-0000-0000-00000000000b")
        );
        assert_eq!(
            request.task_id.as_deref(),
            Some("00000000-0000-0000-0000-00000000000c")
        );
        assert_eq!(
            request.run_id.as_deref(),
            Some("00000000-0000-0000-0000-00000000000d")
        );
        assert_eq!(
            request.dispatch_generation.as_deref(),
            Some("00000000-0000-0000-0000-00000000000e")
        );
        assert_eq!(
            request.lease_id.as_deref(),
            Some("00000000-0000-0000-0000-00000000000f")
        );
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
    fn oversized_result_becomes_a_terminal_failure_contract() {
        let mut outcome = TerminalOutcome::registry_result(
            json!({ "body": "x".repeat(MAX_EXECUTOR_RESULT_BYTES) }),
            None,
        );
        let mut result = outcome.result.take();

        enforce_terminal_result_bound(&mut outcome, &mut result);

        assert!(result.is_none());
        assert_eq!(outcome.status, "error");
        assert_eq!(outcome.receipt_profile, ReceiptProfile::AdapterTerminal);
        assert_eq!(outcome.response_status, StatusCode::BAD_GATEWAY);
        assert!(outcome.return_as_error);
        assert_eq!(
            public_terminal_response(
                &outcome.public_shape,
                json!({"id":"execution-1"}),
                result,
                json!({}),
            )["code"],
            "mcp_result_too_large"
        );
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

    #[test]
    fn http_acceptance_and_logical_rejection_never_produce_success() {
        for (code, body) in [
            (202, json!({"ok":true})),
            (200, json!({"success":false})),
            (200, json!({"ok":false,"error":"rejected"})),
            (201, json!({"status":"pending"})),
            (200, json!({"status":"rejected","ok":true})),
            (200, json!({"status":"completed","state":"queued"})),
            (202, json!({"confirmed":true})),
            (200, json!({"id":"submission-123"})),
        ] {
            let outcome = TerminalOutcome::openapi_response(body, code, "POST", false);
            assert_eq!(outcome.status, "error", "{outcome:?}");
            assert_ne!(outcome.settlement("external_mutation"), "committed");
        }
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn field_receipt_matches_the_execution_and_cannot_be_replaced(pool: PgPool) {
        let mut effect = prepared(json!({"source_kind":"openapi","provider_key":"test"}));
        sqlx::query("INSERT INTO companies(id,slug,display_name) VALUES($1,'field-settlement','Field settlement')")
            .bind(effect.company_id).execute(&pool).await.unwrap();
        for (code, body, action, state, status) in [
            (
                202,
                json!({"ok":true}),
                "authored_openapi_tool_accepted",
                "reconcile_required",
                "error",
            ),
            (
                200,
                json!({"ok":false}),
                "authored_openapi_tool_rejected",
                "failed",
                "error",
            ),
            (
                200,
                json!({"ok":true}),
                "authored_openapi_tool_unconfirmed",
                "reconcile_required",
                "error",
            ),
            (
                201,
                json!({"status":"completed"}),
                "authored_openapi_tool_executed",
                "committed",
                "success",
            ),
        ] {
            effect.execution_id = Uuid::new_v4();
            let approval = Uuid::new_v4();
            let consumed = Uuid::new_v4();
            let flow = json!({"approval_request_id":"spoofed","governed_effect":{
                "state":"prepared","effect_class":"external_mutation","input_digest":effect.input_digest,
                "human_approval":{"approval_request_id":approval,"consumed_receipt_id":consumed,"decided_by":"owner"}
            }});
            let request =
                build_request(&effect, &json!({"invoice":"inv-1"}), &flow, "openapi_http");
            sqlx::query("INSERT INTO company_tool_executions(id,company_id,tool_key,status,flow) VALUES($1,$2,$3,'running',$4)")
                .bind(effect.execution_id).bind(effect.company_id).bind(&effect.tool_key)
                .bind(SqlxJson(flow)).execute(&pool).await.unwrap();
            let outcome = TerminalOutcome::openapi_response(body, code, "POST", false);
            let (_, Json(wire)) = settle_terminal(&pool, &effect, &request, outcome)
                .await
                .unwrap();
            assert_eq!(wire["execution"]["status"], status);
            let lineage = &wire["executor_response"]["evidence"]["lineage"];
            assert_eq!(lineage["approval"]["approval_request_id"], json!(approval));
            assert_eq!(lineage["approval"]["consumed_receipt_id"], json!(consumed));
            assert_eq!(lineage["input_digest"], effect.input_digest);
            assert_eq!(
                lineage["evidence_digest"],
                canonical_digest(&wire["execution"]["result"])
            );
            let stored: String = sqlx::query_scalar("SELECT (payload->'lineage')::text FROM governance_events WHERE company_id=$1 AND subject_id=$2 AND action=$3")
                .bind(effect.company_id).bind(effect.execution_id.to_string()).bind(action)
                .fetch_one(&pool).await.unwrap();
            assert_eq!(serde_json::from_str::<Value>(&stored).unwrap(), *lineage);
            assert_eq!(
                wire["executor_response"]["evidence"]["settlement_state"],
                state
            );
            let replay =
                TerminalOutcome::openapi_response(json!({"completed":true}), 200, "POST", false);
            assert_eq!(
                settle_terminal(&pool, &effect, &request, replay)
                    .await
                    .unwrap_err()
                    .0,
                StatusCode::CONFLICT
            );
            let receipts: Vec<(String,String,String,String)> = sqlx::query_as(
                "SELECT e.status, e.flow#>>'{governed_effect,state}', g.action, g.payload->>'settlement_state'
                 FROM company_tool_executions e JOIN governance_events g
                 ON g.company_id=e.company_id AND g.subject_id=e.id::text
                 WHERE e.id=$1 AND g.subject_type='tool_execution'")
                .bind(effect.execution_id).fetch_all(&pool).await.unwrap();
            assert_eq!(
                receipts,
                vec![(status.into(), state.into(), action.into(), state.into())]
            );
        }
    }

    #[test]
    fn openapi_receipts_distinguish_confirmation_rejection_and_uncertainty() {
        for (code, body, method, slack, disposition, settlement, http) in [
            (
                202,
                json!({"job":"123"}),
                "POST",
                false,
                "accepted",
                "reconcile_required",
                202,
            ),
            (
                200,
                json!({"ok":true}),
                "POST",
                false,
                "unconfirmed",
                "reconcile_required",
                502,
            ),
            (
                200,
                json!({"status":"FAILED"}),
                "POST",
                false,
                "rejected",
                "failed",
                502,
            ),
            (
                200,
                json!({"ok":false}),
                "GET",
                true,
                "rejected",
                "failed",
                502,
            ),
            (
                200,
                json!({"ok":true,"ts":"12.3","channel":"support"}),
                "POST",
                true,
                "confirmed",
                "committed",
                201,
            ),
            (
                200,
                json!({"items":[]}),
                "GET",
                false,
                "confirmed",
                "committed",
                201,
            ),
            (
                201,
                json!({"status":"completed"}),
                "POST",
                false,
                "confirmed",
                "committed",
                201,
            ),
            (
                503,
                json!({"completed":true}),
                "POST",
                false,
                "unconfirmed",
                "reconcile_required",
                502,
            ),
        ] {
            let outcome = TerminalOutcome::openapi_response(body, code, method, slack);
            assert_eq!(
                outcome.response_evidence["provider_disposition"],
                disposition
            );
            let effect_class = if method == "GET" {
                "network_request"
            } else {
                "external_mutation"
            };
            assert_eq!(outcome.settlement(effect_class), settlement);
            assert_eq!(outcome.response_status.as_u16(), http);
            assert_eq!(outcome.confirmed(), settlement == "committed");
        }
    }

    #[test]
    fn terminal_contract_matrix_preserves_adapter_codes_and_receipt_actions() {
        let prepared = prepared(json!({
            "source_kind":"executor_mcp",
            "provider_key":"stripe",
        }));
        let request = build_request(&prepared, &json!({}), &json!({}), "executor_mcp");
        let cases = [
            (
                TerminalOutcome::executor_success(json!({"ok":true}), 200, "charge".into()),
                "authored_executor_mcp_tool_executed",
                "committed",
            ),
            (
                TerminalOutcome::executor_failure(
                    None,
                    "transport failed",
                    None,
                    json!({"adapter":"executor_mcp"}),
                    StatusCode::BAD_GATEWAY,
                ),
                "authored_executor_mcp_tool_failed",
                "reconcile_required",
            ),
            (
                TerminalOutcome::registry_result(json!({"ok":true}), None),
                "authored_registry_mcp_tool_executed",
                "committed",
            ),
            (
                TerminalOutcome::registry_transport_failure("transport failed"),
                "authored_registry_mcp_tool_failed",
                "reconcile_required",
            ),
            (
                TerminalOutcome::openapi_response(json!({"ok":false}), 429, "POST", false),
                "authored_openapi_tool_unconfirmed",
                "reconcile_required",
            ),
            (
                TerminalOutcome::openapi_failure("HTTP call failed"),
                "authored_openapi_tool_failed",
                "reconcile_required",
            ),
        ];

        for (outcome, expected_action, expected_state) in cases {
            let state = outcome.settlement(&prepared.effect_class);
            let (action, evidence) = receipt_contract(
                &prepared,
                &request,
                &outcome,
                outcome.error.as_deref(),
                state,
            );
            assert_eq!(action, expected_action);
            assert_eq!(state, expected_state);
            assert_eq!(evidence["settlement_state"], expected_state);
        }
        assert_eq!(
            IntegrationAdapter::ExecutorMcp.result_too_large_code(),
            "executor_result_too_large"
        );
        assert_eq!(
            IntegrationAdapter::RegistryMcp.result_too_large_code(),
            "mcp_result_too_large"
        );
    }

    #[test]
    fn public_terminal_shapes_preserve_adapter_specific_wire_contracts() {
        let execution = json!({"id":"execution-1"});
        let result = json!({"ok":true});
        let executor_response = json!({"schema":EXECUTOR_RESPONSE_SCHEMA});

        let standard = public_terminal_response(
            &PublicResponseShape::StandardSuccess,
            execution.clone(),
            Some(result.clone()),
            executor_response.clone(),
        );
        assert_eq!(standard["execution"], execution);
        assert_eq!(standard["result"], result);
        assert!(standard.get("sandbox").is_none());

        let openapi = public_terminal_response(
            &PublicResponseShape::OpenApiResponse { http_status: 201 },
            execution.clone(),
            Some(result.clone()),
            executor_response.clone(),
        );
        assert_eq!(openapi["sandbox"], "outbound_http");
        assert_eq!(openapi["http_status"], 201);

        let registry_transport = public_terminal_response(
            &PublicResponseShape::RegistryFailure {
                error: "registry MCP transport failed",
                include_result: false,
            },
            execution,
            None,
            executor_response,
        );
        assert_eq!(registry_transport["error"], "registry MCP transport failed");
        assert!(registry_transport.get("result").is_none());
    }
}
