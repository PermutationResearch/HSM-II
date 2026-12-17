//! HTTP transport for the authenticated, typed runtime-control protocol.
//!
//! This seam deliberately does not pretend that every provider can perform
//! every control.  It authenticates and idempotently receipts each request,
//! performs the one bounded context inspection that Company OS owns, and
//! returns a typed refusal for controls that need a live provider session (or
//! an existing Company OS authority such as the VCS broker) that is not
//! available through this handler.

use axum::{
    extract::{Extension, Path, State},
    http::{HeaderMap, StatusCode},
    routing::post,
    Json, Router,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::types::Json as SqlxJson;
use uuid::Uuid;

use super::http_api::VerifiedMutationAdmission;
use super::runtime_control_protocol::{
    ContextInspection, ControlRequest, ControlResponse, McpLifecycleProjection,
    PermissionDecisionProvenance, PermissionPreview, PERMISSION_PREVIEW_SCHEMA_V1,
    PERMISSION_PROVENANCE_SCHEMA_V1, RUNTIME_CONTROL_SCHEMA_V1,
};
use crate::console::ConsoleState;

use super::host_model_binding::{binding_matches_run, HostModelBinding};

const CONTROL_SCOPE: &str = "runtime_control";
const CONTROL_EVENT_TYPE: &str = "runtime_control_receipt";

pub(crate) fn router() -> Router<ConsoleState> {
    Router::new().route(
        "/api/company/companies/:company_id/agent-runs/:run_id/control",
        post(post_runtime_control),
    )
}

#[derive(sqlx::FromRow)]
struct ControlRunRow {
    task_id: Option<Uuid>,
    external_system: String,
    status: String,
    meta: SqlxJson<Value>,
    cancel_requested_at: Option<chrono::DateTime<chrono::Utc>>,
}

/// Outcome of durably recording an operator's cancel intent on the run row.
struct DurableCancel {
    /// Whether this request was the first to ask.
    first_request: bool,
}

/// Record cancel intent on the run row. Live delivery happens after the
/// surrounding receipt transaction commits; the row is the authority and the
/// executing host's lease heartbeat remains the durable fallback.
///
/// Refuses (without writing) when the run is not `running`: there is nothing
/// to stop, and stamping intent on a finished run would misreport history.
async fn request_durable_cancel_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    run_id: Uuid,
    run: &ControlRunRow,
    actor: &str,
) -> Result<Result<DurableCancel, &'static str>, (StatusCode, Json<Value>)> {
    if run.status != super::run_status::RunStatus::Running.as_str() {
        return Ok(Err("run_not_running"));
    }
    let first_request = run.cancel_requested_at.is_none();
    if first_request {
        let stamped: Option<Uuid> = sqlx::query_scalar(
            r#"UPDATE agent_runs
               SET cancel_requested_at=clock_timestamp(), cancel_requested_by=$3
               WHERE id=$1 AND company_id=$2 AND status='running' AND cancel_requested_at IS NULL
               RETURNING id"#,
        )
        .bind(run_id)
        .bind(company_id)
        .bind(actor)
        .fetch_optional(&mut **tx)
        .await
        .map_err(|error| super::db_err("runtime control durable cancel", error))?;
        if stamped != Some(run_id) {
            // The row is locked FOR UPDATE above, so only a concurrent
            // terminal write on another connection explains this.
            return Ok(Err("run_not_running"));
        }
    }
    Ok(Ok(DurableCancel { first_request }))
}

fn api_error(
    status: StatusCode,
    error: &str,
    message: impl Into<String>,
) -> (StatusCode, Json<Value>) {
    (
        status,
        Json(json!({"error": error, "message": message.into()})),
    )
}

fn request_fingerprint(request: &ControlRequest) -> String {
    // Authentication proofs and their short validity windows are transport
    // facts, not operation identity.  Excluding them makes a retry with a
    // refreshed proof idempotent while still fencing a different operation,
    // target, principal, or payload under the same key.
    let canonical_payload = canonical_json(&request.payload);
    let canonical = json!({
        "schema": request.schema,
        "run_id": request.run_id,
        "operation": request.operation,
        "principal": request.principal,
        "payload": super::work_package_governance::redact_value(&request.payload),
        // Redaction is required before persisting or logging the request, but
        // two different secret-shaped payloads must not collapse to one
        // idempotency identity. Keep an opaque digest of the canonical input
        // alongside the bounded redacted projection.
        "payload_digest": format!(
            "sha256:{:x}",
            Sha256::digest(canonical_payload.to_string().as_bytes())
        ),
    });
    format!("{:x}", Sha256::digest(canonical.to_string().as_bytes()))
}

fn canonical_json(value: &Value) -> Value {
    match value {
        Value::Object(object) => {
            let mut keys: Vec<_> = object.keys().collect();
            keys.sort();
            Value::Object(
                keys.into_iter()
                    .map(|key| (key.clone(), canonical_json(&object[key])))
                    .collect(),
            )
        }
        Value::Array(items) => Value::Array(items.iter().map(canonical_json).collect()),
        other => other.clone(),
    }
}

fn response_from_receipt(
    payload: Value,
    event_id: Uuid,
) -> Result<ControlResponse, (StatusCode, Json<Value>)> {
    let response = payload.get("response").cloned().ok_or_else(|| {
        api_error(
            StatusCode::CONFLICT,
            "runtime_control_receipt_missing",
            "idempotency receipt has no response",
        )
    })?;
    let mut response: ControlResponse = serde_json::from_value(response).map_err(|error| {
        api_error(
            StatusCode::CONFLICT,
            "runtime_control_receipt_invalid",
            format!("idempotency receipt response is invalid: {error}"),
        )
    })?;
    response.receipt_event_id = Some(event_id);
    Ok(response)
}

/// Project one context component into bounded accounting metadata.
///
/// Provider prompts, tool schemas, memory bodies, messages, and attachments
/// are intentionally not returned by the control plane. Hosts may attach
/// non-secret accounting under the named component (digest/count/token/byte
/// fields); only those fields are copied into the inspection projection. This
/// keeps the inspection useful for budget/debug surfaces without turning it
/// into a prompt exfiltration endpoint.
fn bounded_context_component(
    meta: &Value,
    envelope: Option<&Value>,
    name: &str,
    fallback_digest: Option<&Value>,
) -> Value {
    let source = envelope
        .and_then(|value| value.get(name))
        .or_else(|| {
            envelope
                .and_then(|value| value.get("context_accounting"))
                .and_then(|accounting| accounting.get(name))
        })
        .or_else(|| meta.get(name));
    let Some(source) = source.and_then(Value::as_object) else {
        let mut empty = json!({
            "redacted": true,
            "available": false,
            "source": "not_attached",
        });
        if let Some(digest) = fallback_digest.and_then(Value::as_str) {
            empty["digest"] = Value::String(digest.to_owned());
        }
        return empty;
    };

    let mut bounded = json!({
        "redacted": true,
        "available": true,
        "source": "run_context_metadata",
    });
    for key in ["digest", "context_digest", "prompt_digest", "input_digest"] {
        if let Some(value) = source.get(key).and_then(Value::as_str) {
            bounded[key] = Value::String(value.to_owned());
        }
    }
    for key in ["item_count", "token_count", "bytes", "chars", "turn_count"] {
        if let Some(value) = source.get(key).and_then(Value::as_i64).filter(|v| *v >= 0) {
            bounded[key] = Value::Number(value.into());
        }
    }
    bounded
}

fn bounded_context_value(meta: &Value, envelope: Option<&Value>, key: &str) -> Option<Value> {
    envelope
        .and_then(|value| value.get(key))
        .or_else(|| {
            envelope
                .and_then(|value| value.get("context_accounting"))
                .and_then(|accounting| accounting.get(key))
        })
        .or_else(|| meta.get(key))
        .cloned()
        .and_then(|value| match value {
            Value::Number(number) if number.as_i64().is_some_and(|value| value >= 0) => {
                Some(Value::Number(number))
            }
            Value::Object(object) => object
                .get("value")
                .and_then(Value::as_i64)
                .filter(|value| *value >= 0)
                .map(|value| Value::Number(value.into())),
            _ => None,
        })
}

fn bounded_rewind_preview(run_id: Uuid, row: &ControlRunRow) -> Value {
    let envelope = row.meta.0.get("execution_envelope");
    let source = |key: &str| {
        envelope
            .and_then(|value| value.get(key))
            .or_else(|| row.meta.0.get(key))
    };
    let checkpoint_refs = source("checkpoint_refs")
        .and_then(Value::as_array)
        .map(|values| {
            values
                .iter()
                .filter_map(Value::as_str)
                .take(50)
                .map(|value| {
                    json!({
                        "present": true,
                        "digest": format!("sha256:{:x}", Sha256::digest(value.as_bytes())),
                    })
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let vcs_points = source("vcs_rewind_points")
        .and_then(Value::as_array)
        .map(|values| {
            values
                .iter()
                .take(50)
                .filter_map(Value::as_object)
                .map(|point| {
                    let mut bounded = json!({});
                    for key in ["phase_boundary", "status", "content_digest"] {
                        if let Some(value) = point.get(key).and_then(Value::as_str) {
                            bounded[key] = Value::String(value.to_owned());
                        }
                    }
                    if let Some(snapshot_id) = point.get("snapshot_id").and_then(Value::as_str) {
                        bounded["snapshot"] = json!({
                            "present": true,
                            "digest": format!("sha256:{:x}", Sha256::digest(snapshot_id.as_bytes())),
                        });
                    }
                    bounded
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let points = json!({
        "checkpoint_refs": checkpoint_refs,
        "vcs_rewind_points": vcs_points,
    });
    let preview_id = format!(
        "rewind-preview:{:x}",
        Sha256::digest(format!("{run_id}:{points}").as_bytes())
    );
    let preview = super::runtime_control_protocol::RewindPreview {
        schema: super::runtime_control_protocol::REWIND_PREVIEW_SCHEMA_V1.into(),
        run_id,
        preview_id,
        available: points["checkpoint_refs"]
            .as_array()
            .is_some_and(|v| !v.is_empty())
            || points["vcs_rewind_points"]
                .as_array()
                .is_some_and(|v| !v.is_empty()),
        points,
    };
    if preview.validate().is_err() {
        return json!({
            "schema": super::runtime_control_protocol::REWIND_PREVIEW_SCHEMA_V1,
            "run_id": run_id,
            "preview_id": format!("rewind-preview:{run_id}"),
            "available": false,
            "points": {"checkpoint_refs": [], "vcs_rewind_points": []},
        });
    }
    serde_json::to_value(preview).unwrap_or_else(|_| {
        json!({
            "schema": super::runtime_control_protocol::REWIND_PREVIEW_SCHEMA_V1,
            "run_id": run_id,
            "preview_id": format!("rewind-preview:{run_id}"),
            "available": false,
            "points": {"checkpoint_refs": [], "vcs_rewind_points": []},
        })
    })
}

fn bounded_context(run_id: Uuid, row: &ControlRunRow) -> Value {
    let envelope = row.meta.0.get("execution_envelope");
    let envelope_value = |key: &str| envelope.and_then(|value| value.get(key));
    let context_digest = envelope_value("context_digest")
        .or_else(|| row.meta.0.get("context_digest"))
        .cloned()
        .unwrap_or(Value::Null);
    let prompt_digest = envelope_value("prompt_digest")
        .or_else(|| row.meta.0.get("prompt_digest"))
        .cloned()
        .unwrap_or(Value::Null);
    let inspection = ContextInspection {
        schema: super::runtime_control_protocol::CONTEXT_INSPECTION_SCHEMA_V1.into(),
        run_id,
        system_prompt: bounded_context_component(
            &row.meta.0,
            envelope,
            "system_prompt",
            Some(&prompt_digest),
        ),
        tools: bounded_context_component(&row.meta.0, envelope, "tools", None),
        deferred_tools: bounded_context_component(&row.meta.0, envelope, "deferred_tools", None),
        memory: bounded_context_component(&row.meta.0, envelope, "memory", None),
        messages: bounded_context_component(&row.meta.0, envelope, "messages", None),
        attachments: bounded_context_component(&row.meta.0, envelope, "attachments", None),
        model_window: bounded_context_value(&row.meta.0, envelope, "model_window")
            .and_then(|value| value.as_i64()),
        reserved_output_budget: bounded_context_value(
            &row.meta.0,
            envelope,
            "reserved_output_budget",
        )
        .and_then(|value| value.as_i64()),
        compaction: envelope_value("compaction")
            .or_else(|| {
                envelope
                    .and_then(|value| value.get("context_accounting"))
                    .and_then(|accounting| accounting.get("compaction"))
            })
            .cloned()
            .map(|value| {
                let mut bounded = json!({"state": "unknown"});
                if let Some(object) = value.as_object() {
                    if let Some(state) = object.get("state").and_then(Value::as_str) {
                        bounded["state"] = Value::String(state.to_owned());
                    }
                    for key in ["kept_messages", "dropped_messages", "summary_tokens"] {
                        if let Some(number) = object
                            .get(key)
                            .and_then(Value::as_i64)
                            .filter(|value| *value >= 0)
                        {
                            bounded[key] = Value::Number(number.into());
                        }
                    }
                }
                bounded
            })
            .unwrap_or_else(|| json!({"state": "unknown"})),
    };
    json!({
        "run_status": row.status,
        "task_id": row.task_id,
        "context_digest": context_digest,
        "prompt_digest": prompt_digest,
        "model": {
            "provider": row.meta.0.get("provider"),
            "requested_model": row.meta.0.get("requested_model"),
            "effective_model": row.meta.0.get("effective_model").or_else(|| row.meta.0.get("model")),
            "source": row.meta.0.get("model_source"),
            "fallback_reason": row.meta.0.get("fallback_reason"),
        },
        "context": inspection,
        "host_model_binding": row.meta.0.get(super::host_model_binding::HOST_MODEL_BINDING_META_KEY),
    })
}

fn bounded_mcp_status(run_id: Uuid, row: &ControlRunRow, request: &ControlRequest) -> Value {
    let source = row.meta.0.get("mcp").and_then(Value::as_object);
    let connector_id = request
        .payload
        .get("connector_id")
        .and_then(Value::as_str)
        .or_else(|| {
            source
                .and_then(|value| value.get("connector_id"))
                .and_then(Value::as_str)
        })
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("run:{run_id}"));
    let capabilities = source
        .and_then(|value| value.get("capabilities"))
        .and_then(Value::as_array)
        .map(|values| {
            values
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let projection = McpLifecycleProjection {
        schema: super::runtime_control_protocol::MCP_LIFECYCLE_SCHEMA_V1.into(),
        connector_id,
        status: source
            .and_then(|value| value.get("status"))
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .into(),
        capabilities,
        enabled: source
            .and_then(|value| value.get("enabled"))
            .and_then(Value::as_bool)
            .unwrap_or(false),
        reconnect_allowed: source
            .and_then(|value| value.get("reconnect_allowed"))
            .and_then(Value::as_bool)
            .unwrap_or(false),
        oauth_state: source
            .and_then(|value| value.get("oauth_state"))
            .and_then(Value::as_str)
            .unwrap_or("not_exposed")
            .into(),
        resource_count: source
            .and_then(|value| value.get("resource_count"))
            .and_then(Value::as_u64)
            .unwrap_or(0),
        prompt_count: source
            .and_then(|value| value.get("prompt_count"))
            .and_then(Value::as_u64)
            .unwrap_or(0),
        elicitation_pending: source
            .and_then(|value| value.get("elicitation_pending"))
            .and_then(Value::as_bool)
            .unwrap_or(false),
    };
    // This projection is assembled only from bounded, already-redacted run
    // metadata.  A malformed producer value is surfaced as an explicit
    // unknown status rather than returned as asserted connector authority.
    if projection.validate().is_err() {
        return json!({
            "schema": super::runtime_control_protocol::MCP_LIFECYCLE_SCHEMA_V1,
            "connector_id": format!("run:{run_id}"),
            "status": "invalid_projection",
            "capabilities": [],
            "enabled": false,
            "reconnect_allowed": false,
            "oauth_state": "not_exposed",
            "resource_count": 0,
            "prompt_count": 0,
            "elicitation_pending": false,
        });
    }
    json!({"run_status": row.status, "mcp": projection})
}

fn bounded_permission_preview(
    run_id: Uuid,
    row: &ControlRunRow,
    request: &ControlRequest,
) -> Value {
    let tool_name = request
        .payload
        .get("tool_name")
        .or_else(|| request.payload.get("tool"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("unknown")
        .to_string();
    let input = request
        .payload
        .get("input")
        .or_else(|| request.payload.get("arguments"))
        .cloned()
        .unwrap_or_else(|| json!({}));
    // Compute the identity from the canonical submitted input before
    // redaction.  The redacted projection is what may be returned or stored,
    // but hashing it would make two different secret-shaped requests share a
    // permission decision and receipt identity.
    let input_digest = format!(
        "sha256:{:x}",
        Sha256::digest(canonical_json(&input).to_string().as_bytes())
    );
    let scope = request
        .payload
        .get("scope")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| format!("tool:{tool_name}"));

    // Policy evidence is optional on older runs.  When it is absent the safe
    // result is an explicit approval gate, never an inferred allow.
    let policy = row
        .meta
        .0
        .get("permission_policy")
        .or_else(|| row.meta.0.get("permissions"));
    let matches_scope = |key: &str| {
        policy
            .and_then(|value| value.get(key))
            .and_then(Value::as_array)
            .is_some_and(|values| {
                values.iter().any(|value| {
                    value
                        .as_str()
                        .is_some_and(|candidate| candidate == scope || candidate == tool_name)
                })
            })
    };
    let (decision, allowed, source, reason) = if matches_scope("deny") || matches_scope("denied") {
        (
            "deny",
            false,
            "policy",
            "the server policy explicitly denies this scope",
        )
    } else if matches_scope("allow") || matches_scope("allowed") {
        (
            "allow",
            true,
            "policy",
            "the server policy explicitly allows this scope",
        )
    } else {
        (
            "awaiting_approval",
            false,
            "company_os",
            "no policy-backed decision is attached to this run",
        )
    };
    let classification = policy
        .and_then(|value| value.get("classification"))
        .and_then(Value::as_str)
        .filter(|value| matches!(*value, "temporary" | "permanent"))
        .unwrap_or("temporary");
    let expires_at_ms = policy
        .and_then(|value| value.get("expires_at_ms"))
        .and_then(Value::as_i64);
    let provenance = PermissionDecisionProvenance {
        schema: PERMISSION_PROVENANCE_SCHEMA_V1.into(),
        scope,
        source: source.into(),
        reason: reason.into(),
        expires_at_ms,
        input_digest,
        classification: classification.into(),
    };
    let preview = PermissionPreview {
        schema: PERMISSION_PREVIEW_SCHEMA_V1.into(),
        run_id,
        tool_name,
        decision: decision.into(),
        allowed,
        provenance,
    };
    // All values above are server-composed. Keep this guard so a future policy
    // projection change cannot silently emit an invalid preview envelope.
    if preview.validate().is_err() {
        return json!({
            "schema": PERMISSION_PREVIEW_SCHEMA_V1,
            "run_id": run_id,
            "decision": "awaiting_approval",
            "allowed": false,
            "error_code": "permission_preview_invalid",
        });
    }
    json!(preview)
}

/// A model-change control is a host request for the next turn, not a mutable
/// rewrite of the run's immutable admission snapshot.  Still, the requested
/// binding must belong to the same host authority that admitted this run; a
/// valid Claude/Zeron binding must never be smuggled into a Codex (or
/// unattended) run through the control channel.
fn validate_model_change_authority(
    run: &ControlRunRow,
    requested: &Value,
) -> Result<HostModelBinding, (StatusCode, Json<Value>)> {
    let requested = HostModelBinding::parse(requested, None).map_err(|error| {
        api_error(
            StatusCode::BAD_REQUEST,
            "runtime_control_model_binding_invalid",
            error,
        )
    })?;
    if requested.source == super::host_model_binding::SOURCE_COMPANY_ADOPTED_FALLBACK {
        return Err(api_error(
            StatusCode::CONFLICT,
            "runtime_control_model_fallback_forbidden",
            "a live model change cannot invent or re-adopt the Company fallback; admit a new unattended turn instead",
        ));
    }
    let Some(current_value) = run
        .meta
        .0
        .get(super::host_model_binding::HOST_MODEL_BINDING_META_KEY)
    else {
        return Err(api_error(
            StatusCode::CONFLICT,
            "runtime_control_model_authority_missing",
            "model changes require the immutable host binding that admitted the current run",
        ));
    };
    let current = HostModelBinding::parse(current_value, None).map_err(|error| {
        api_error(
            StatusCode::CONFLICT,
            "runtime_control_model_authority_invalid",
            format!("current run host model binding is invalid: {error}"),
        )
    })?;
    if current.source != requested.source
        || current.attestation.authority != requested.attestation.authority
    {
        return Err(api_error(
            StatusCode::CONFLICT,
            "runtime_control_model_authority_contradiction",
            "model changes must remain within the host authority that admitted the run",
        ));
    }
    if !binding_matches_run(&requested, &run.external_system, &run.meta.0) {
        return Err(api_error(
            StatusCode::CONFLICT,
            "runtime_control_model_authority_mismatch",
            format!(
                "requested model binding source {:?} contradicts run external_system {:?}",
                requested.source, run.external_system
            ),
        ));
    }
    Ok(requested)
}

pub(crate) async fn post_runtime_control(
    State(st): State<ConsoleState>,
    Path((company_id, run_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(request): Json<ControlRequest>,
) -> Result<Json<ControlResponse>, (StatusCode, Json<Value>)> {
    admission.require_company(company_id)?;
    if request.run_id != run_id {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            "runtime_control_target_mismatch",
            "request run_id must match the route target",
        ));
    }
    if request.principal.subject != admission.actor {
        return Err(api_error(
            StatusCode::FORBIDDEN,
            "runtime_control_principal_mismatch",
            "embedded principal does not match the authenticated transport principal",
        ));
    }
    if request.authentication.scheme != "verified_mutation_admission" {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            "runtime_control_auth_scheme_unsupported",
            "runtime controls require the verified mutation admission transport proof",
        ));
    }
    request
        .validate(chrono::Utc::now().timestamp_millis())
        .map_err(|error| api_error(StatusCode::BAD_REQUEST, "runtime_control_invalid", error))?;
    let Some(pool) = st.company_db.as_ref() else {
        return Err(super::no_db());
    };

    let mut tx = pool
        .begin()
        .await
        .map_err(|error| super::db_err("runtime control transaction", error))?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    if actor != request.principal.subject {
        return Err(api_error(
            StatusCode::UNAUTHORIZED,
            "runtime_control_principal_changed",
            "authenticated principal changed during handler admission",
        ));
    }

    let Some(run) = sqlx::query_as::<_, ControlRunRow>(
        "SELECT task_id,external_system,status,meta,cancel_requested_at FROM agent_runs WHERE id=$1 AND company_id=$2 FOR UPDATE",
    )
    .bind(run_id)
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| super::db_err("runtime control run lookup", error))?
    else {
        return Err(api_error(
            StatusCode::NOT_FOUND,
            "run_not_found",
            "run does not belong to the company",
        ));
    };

    // Validate model-change authority against the locked run before touching
    // idempotency or dispatch state.  The new binding is recorded as control
    // evidence below, but it never mutates `agent_runs.meta` in this handler;
    // the host must admit a new turn/run for the changed immutable snapshot.
    let model_change_binding = if matches!(
        &request.operation,
        super::runtime_control_protocol::ControlOperation::SetModel
    ) {
        let binding = request
            .payload
            .get("host_model_binding")
            .or_else(|| request.payload.get("model_binding"))
            .ok_or_else(|| {
                api_error(
                    StatusCode::BAD_REQUEST,
                    "runtime_control_model_binding_required",
                    "model change requires an authenticated host_model_binding",
                )
            })?;
        Some(validate_model_change_authority(&run, binding)?)
    } else {
        None
    };

    let fingerprint = request_fingerprint(&request);
    let inserted = sqlx::query_scalar::<_, bool>(
        r#"INSERT INTO request_idempotency(company_id,scope,idempotency_key,request_hash)
           VALUES($1,$2,$3,$4)
           ON CONFLICT(company_id,scope,idempotency_key) DO NOTHING
           RETURNING true"#,
    )
    .bind(company_id)
    .bind(CONTROL_SCOPE)
    .bind(&request.idempotency_key)
    .bind(&fingerprint)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| super::db_err("runtime control idempotency", error))?;
    if inserted.is_none() {
        let existing_hash: Option<String> = sqlx::query_scalar(
            "SELECT request_hash FROM request_idempotency WHERE company_id=$1 AND scope=$2 AND idempotency_key=$3",
        )
        .bind(company_id)
        .bind(CONTROL_SCOPE)
        .bind(&request.idempotency_key)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|error| super::db_err("runtime control idempotency lookup", error))?;
        if existing_hash.as_deref() != Some(fingerprint.as_str()) {
            return Err(api_error(
                StatusCode::CONFLICT,
                "runtime_control_idempotency_conflict",
                "idempotency key was already used for a different control request",
            ));
        }
        let receipt: Option<(Uuid, SqlxJson<Value>)> = sqlx::query_as(
            r#"SELECT id,payload FROM run_execution_events
               WHERE company_id=$1 AND run_id=$2 AND event_type=$3
                 AND payload->>'idempotency_key'=$4
               ORDER BY event_seq DESC LIMIT 1"#,
        )
        .bind(company_id)
        .bind(run_id)
        .bind(CONTROL_EVENT_TYPE)
        .bind(&request.idempotency_key)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|error| super::db_err("runtime control receipt replay", error))?;
        let Some((event_id, payload)) = receipt else {
            return Err(api_error(
                StatusCode::CONFLICT,
                "runtime_control_receipt_missing",
                "idempotency key exists without a completed runtime-control receipt",
            ));
        };
        let response = response_from_receipt(payload.0, event_id)?;
        tx.commit()
            .await
            .map_err(|error| super::db_err("runtime control replay commit", error))?;
        return Ok(Json(response));
    }

    // Descendant runs (subagent children, fork branches) stamped by an
    // accepted interrupt/stop in this transaction; delivered live after commit.
    let mut cascaded_run_ids: Vec<Uuid> = Vec::new();
    let mut response = match request.operation {
        super::runtime_control_protocol::ControlOperation::CancelQueuedInput => {
            match super::run_steer::cancel_queued(run_id) {
                Ok(first_request) => ControlResponse {
                    schema: RUNTIME_CONTROL_SCHEMA_V1.into(),
                    request_id: request.request_id,
                    run_id,
                    accepted: true,
                    status: "requested".into(),
                    error_code: None,
                    capability: request.operation.clone().capability().into(),
                    receipt_event_id: None,
                    payload: json!({
                        "effect": "queued_input_cancellation_requested",
                        "first_request": first_request,
                        "worker_owns_queue_drain": true,
                    }),
                },
                Err(error) => request.typed_refusal(
                    match error {
                        super::run_steer::QueuedCancelError::NoLiveSession => "no_live_session",
                        super::run_steer::QueuedCancelError::QueueFull => "queue_full",
                        super::run_steer::QueuedCancelError::SessionClosed => "session_closed",
                    },
                    &error.to_string(),
                ),
            }
        }
        super::runtime_control_protocol::ControlOperation::InterveneRules => {
            let intervention = serde_json::from_value::<
                super::runtime_control_protocol::StreamRuleIntervention,
            >(request.payload.clone())
            .map_err(|error| {
                api_error(
                    StatusCode::BAD_REQUEST,
                    "runtime_control_rule_intervention_invalid",
                    format!("stream rule intervention payload is invalid: {error}"),
                )
            })?;
            match super::run_steer::deliver_rule_intervention(run_id, intervention.clone()).await {
                Ok(delivery) => ControlResponse {
                    schema: RUNTIME_CONTROL_SCHEMA_V1.into(),
                    request_id: request.request_id,
                    run_id,
                    accepted: true,
                    status: "delivered".into(),
                    error_code: None,
                    capability: request.operation.clone().capability().into(),
                    receipt_event_id: None,
                    payload: json!({
                        "effect": "stream_rule_intervention_delivered",
                        "mode": intervention.mode.as_str(),
                        "previous_revision": intervention.expected_revision,
                        "rule_revision": delivery.revision,
                        "intervention_digest": delivery.digest,
                        "rules": intervention.rules.iter().map(|rule| {
                            super::work_package_governance::redact_text(rule)
                        }).collect::<Vec<_>>(),
                        "reason": super::work_package_governance::redact_text(&intervention.reason),
                        "delivery": "worker_stdin_write_confirmed",
                        "scope": "subsequent_stream_activity",
                        "capability_expansion": false,
                    }),
                },
                Err(error) => request.typed_refusal(
                    match error {
                        super::run_steer::RuleInterventionError::NoLiveSession => "no_live_session",
                        super::run_steer::RuleInterventionError::SessionClosed => "session_closed",
                        super::run_steer::RuleInterventionError::QueueFull => "queue_full",
                        super::run_steer::RuleInterventionError::InvalidPayload => {
                            "invalid_rule_intervention"
                        }
                        super::run_steer::RuleInterventionError::Unsupported => {
                            "rule_intervention_unsupported"
                        }
                        super::run_steer::RuleInterventionError::RevisionConflict { .. } => {
                            "rule_revision_conflict"
                        }
                    },
                    &error.to_string(),
                ),
            }
        }
        super::runtime_control_protocol::ControlOperation::Interrupt => {
            match request_durable_cancel_tx(&mut tx, company_id, run_id, &run, &actor).await? {
                Ok(cancel) => {
                    cascaded_run_ids =
                        cascade_cancel_tx(&mut tx, company_id, run_id, &actor).await?;
                    ControlResponse {
                        schema: RUNTIME_CONTROL_SCHEMA_V1.into(),
                        request_id: request.request_id,
                        run_id,
                        accepted: true,
                        status: "requested".into(),
                        error_code: None,
                        capability: request.operation.clone().capability().into(),
                        receipt_event_id: None,
                        payload: json!({
                            "effect": "cancellation_requested",
                            "first_request": cancel.first_request,
                            "delivery": "durable",
                            "live_delivery_after_commit": true,
                            "worker_owns_terminal_settlement": true,
                            "cascaded_run_ids": &cascaded_run_ids,
                        }),
                    }
                }
                Err(code) => {
                    request.typed_refusal(code, "run is not running; there is nothing to interrupt")
                }
            }
        }
        super::runtime_control_protocol::ControlOperation::StopTask => {
            let response =
                match request_durable_cancel_tx(&mut tx, company_id, run_id, &run, &actor).await? {
                    Ok(cancel) => {
                        cascaded_run_ids =
                            cascade_cancel_tx(&mut tx, company_id, run_id, &actor).await?;
                        ControlResponse {
                            schema: RUNTIME_CONTROL_SCHEMA_V1.into(),
                            request_id: request.request_id,
                            run_id,
                            accepted: true,
                            status: "requested".into(),
                            error_code: None,
                            capability: request.operation.clone().capability().into(),
                            receipt_event_id: None,
                            payload: json!({
                                "effect": "task_stop_requested",
                                "first_request": cancel.first_request,
                                "delivery": "durable",
                                "live_delivery_after_commit": true,
                                "worker_owns_terminal_settlement": true,
                                "task_stop_state": "requested",
                                "cascaded_run_ids": &cascaded_run_ids,
                            }),
                        }
                    }
                    Err(code) => {
                        request.typed_refusal(code, "run is not running; there is nothing to stop")
                    }
                };
            if response.accepted {
                // Keep the task-stop intent durable without prematurely
                // marking the run/task terminal. The live worker still owns
                // the cancellation-safe settlement transition; this marker
                // distinguishes an operator task stop from a generic
                // interrupt during recovery and replay.
                let mut meta = run.meta.0.clone();
                if let Some(object) = meta.as_object_mut() {
                    object.insert(
                        "task_stop".into(),
                        json!({
                            "state": "requested",
                            "request_id": request.request_id,
                            "actor": request.principal.subject.clone(),
                            "requested_at_ms": chrono::Utc::now().timestamp_millis(),
                        }),
                    );
                }
                sqlx::query("UPDATE agent_runs SET meta=$3 WHERE id=$1 AND company_id=$2")
                    .bind(run_id)
                    .bind(company_id)
                    .bind(SqlxJson(meta))
                    .execute(&mut *tx)
                    .await
                    .map_err(|error| super::db_err("runtime control task stop marker", error))?;
            }
            response
        }
        super::runtime_control_protocol::ControlOperation::InspectContext => ControlResponse {
            schema: RUNTIME_CONTROL_SCHEMA_V1.into(),
            request_id: request.request_id,
            run_id,
            accepted: true,
            status: "completed".into(),
            error_code: None,
            capability: request.operation.clone().capability().into(),
            receipt_event_id: None,
            payload: bounded_context(run_id, &run),
        },
        super::runtime_control_protocol::ControlOperation::McpStatus => ControlResponse {
            schema: RUNTIME_CONTROL_SCHEMA_V1.into(),
            request_id: request.request_id,
            run_id,
            accepted: true,
            status: "completed".into(),
            error_code: None,
            capability: request.operation.clone().capability().into(),
            receipt_event_id: None,
            payload: bounded_mcp_status(run_id, &run, &request),
        },
        super::runtime_control_protocol::ControlOperation::PermissionPreview => ControlResponse {
            schema: RUNTIME_CONTROL_SCHEMA_V1.into(),
            request_id: request.request_id,
            run_id,
            accepted: true,
            status: "completed".into(),
            error_code: None,
            capability: request.operation.clone().capability().into(),
            receipt_event_id: None,
            payload: bounded_permission_preview(run_id, &run, &request),
        },
        super::runtime_control_protocol::ControlOperation::RewindPreview => ControlResponse {
            schema: RUNTIME_CONTROL_SCHEMA_V1.into(),
            request_id: request.request_id,
            run_id,
            accepted: true,
            status: "completed".into(),
            error_code: None,
            capability: request.operation.clone().capability().into(),
            receipt_event_id: None,
            payload: bounded_rewind_preview(run_id, &run),
        },
        super::runtime_control_protocol::ControlOperation::DetachToolCall
        | super::runtime_control_protocol::ControlOperation::UndetachToolCall => {
            // Validated at the protocol boundary: `call_id` is present.
            let call_id = request
                .payload
                .get("call_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or_default()
                .to_owned();
            let detach = matches!(
                request.operation,
                super::runtime_control_protocol::ControlOperation::DetachToolCall
            );
            let outcome = if detach {
                let reason = request
                    .payload
                    .get("reason")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|reason| !reason.is_empty() && reason.len() <= 1024)
                    .unwrap_or("operator detach");
                super::detached_work::request_detach(company_id, run_id, &call_id, reason)
            } else {
                super::detached_work::request_undetach(company_id, run_id, &call_id)
            };
            match outcome {
                Ok(snapshot) => ControlResponse {
                    schema: RUNTIME_CONTROL_SCHEMA_V1.into(),
                    request_id: request.request_id,
                    run_id,
                    accepted: true,
                    status: "requested".into(),
                    error_code: None,
                    capability: request.operation.clone().capability().into(),
                    receipt_event_id: None,
                    payload: json!({
                        "effect": if detach {
                            "tool_call_detach_requested"
                        } else {
                            "tool_call_undetach_requested"
                        },
                        "call_id": call_id,
                        "session_id": snapshot.session_id,
                        "running_detached": snapshot.running_detached,
                        "delivery": "in_process",
                        "executor_owns_stub_and_landing": true,
                    }),
                },
                Err(error) => request.typed_refusal(error.code(), &error.to_string()),
            }
        }
        super::runtime_control_protocol::ControlOperation::PermissionResponse
        | super::runtime_control_protocol::ControlOperation::SetModel
        | super::runtime_control_protocol::ControlOperation::RewindApply
        | super::runtime_control_protocol::ControlOperation::McpReconnect
        | super::runtime_control_protocol::ControlOperation::McpToggle
        | super::runtime_control_protocol::ControlOperation::ElicitationResponse => {
            match crate::runtime_control::dispatch_control(request.clone()) {
                Ok(()) => ControlResponse {
                    schema: RUNTIME_CONTROL_SCHEMA_V1.into(),
                    request_id: request.request_id,
                    run_id,
                    accepted: true,
                    status: "requested".into(),
                    error_code: None,
                    capability: request.operation.clone().capability().into(),
                    receipt_event_id: None,
                    payload: json!({
                        "effect": "control_delivered_to_host_executor",
                        "provider_effect_pending": true,
                        "receipt_owner": "host_runtime_event",
                    }),
                },
                Err(error) => request.typed_refusal(
                    match error {
                        crate::runtime_control::ControlDispatchError::NoLiveSession => {
                            "no_live_control_executor"
                        }
                        crate::runtime_control::ControlDispatchError::QueueFull => {
                            "control_executor_queue_full"
                        }
                        crate::runtime_control::ControlDispatchError::SessionClosed => {
                            "control_executor_closed"
                        }
                    },
                    &error.to_string(),
                ),
            }
        }
    };
    let receipt_payload = json!({
        "schema": RUNTIME_CONTROL_SCHEMA_V1,
        "request_id": request.request_id,
        "idempotency_key": request.idempotency_key,
        "operation": request.operation,
        "principal": request.principal,
        "response": response,
        "governance": super::work_package_governance::redact_value(&governance),
        // A model-change request is deliberately outside the normal
        // `receipt` projection: the run binding is immutable, so the next
        // admitted turn—not this control receipt—becomes authoritative for
        // the new model. Keeping the complete non-secret binding here still
        // makes the operator request auditable without pretending the current
        // run used it.
        "model_change": model_change_binding.as_ref().map(|binding| json!({
            "provider": binding.provider.clone(),
            "requested_model": binding.requested_model.clone(),
            "effective_model": binding.effective_model.clone(),
            "source": binding.source.clone(),
            "fallback_reason": binding.fallback_reason.clone(),
            "host_model_binding": binding,
            "authority": "next_turn_admission",
        })),
    });
    let row = super::run_execution_events::append_guarded_tx(
        &mut tx,
        run_id,
        company_id,
        run.task_id,
        &super::run_execution_events::AppendRunEventBody {
            event_type: CONTROL_EVENT_TYPE.into(),
            phase: Some("completed".into()),
            lane: Some("runtime_control".into()),
            backend: Some("company_os".into()),
            model: None,
            tool_name: None,
            duration_ms: None,
            error_code: response.error_code.clone(),
            fallback_reason: None,
            payload: Some(receipt_payload),
        },
    )
    .await
    .map_err(|error| super::db_err("runtime control receipt", error))?;
    response.receipt_event_id = Some(row.id);
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "agent_run.runtime_control",
        "agent_run",
        &run_id.to_string(),
        json!({
            "schema": RUNTIME_CONTROL_SCHEMA_V1,
            "request_id": request.request_id,
            "idempotency_key": request.idempotency_key,
            "operation": request.operation,
            "accepted": response.accepted,
            "status": response.status,
            "error_code": response.error_code,
            "run_event_id": row.id,
            "task_id": run.task_id,
            "cascaded_run_ids": &cascaded_run_ids,
        }),
        &governance,
    )
    .await?;
    let cancels_run = matches!(
        request.operation,
        super::runtime_control_protocol::ControlOperation::Interrupt
            | super::runtime_control_protocol::ControlOperation::StopTask
    ) && response.accepted;
    if cancels_run {
        // The durable job ledger settles in the same transaction as the
        // cancel receipt; the live abort below is best-effort after commit.
        super::background_jobs::cancel_run_jobs_tx(&mut tx, company_id, run_id, &actor)
            .await
            .map_err(|error| super::db_err("runtime control background job cancel", error))?;
    }
    tx.commit()
        .await
        .map_err(|error| super::db_err("runtime control commit", error))?;
    if cancels_run {
        // The durable row is authoritative and the response carrying it has
        // already been persisted for exact idempotent replay. Live delivery is
        // deliberately best-effort after commit, so its process-local outcome
        // must not mutate that replayable response.
        let _ = super::run_steer::cancel(run_id);
        // Detached tool work must not outlive the run that admitted it.
        let _ = super::detached_work::cancel_run(company_id, run_id);
        super::run_cancellation::deliver_live_cancel(company_id, &cascaded_run_ids);
    }
    Ok(Json(response))
}

/// Cascade an accepted cancel to the run's descendants in the same
/// transaction. The target itself was stamped by [`request_durable_cancel_tx`]
/// and is never reported as cascaded.
async fn cascade_cancel_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    run_id: Uuid,
    actor: &str,
) -> Result<Vec<Uuid>, (StatusCode, Json<Value>)> {
    let mut cascaded = super::run_cancellation::request_cancel_tx(
        tx,
        company_id,
        super::run_cancellation::LiveRunSelector::RunTree(run_id),
        actor,
    )
    .await
    .map_err(|error| super::db_err("runtime control cascade cancel", error))?;
    cascaded.retain(|id| *id != run_id);
    Ok(cascaded)
}

#[cfg(test)]
mod tests {
    use axum::extract::{Extension, Path, State};
    use axum::http::HeaderMap;
    use axum::Json;
    use serde_json::{json, Value};
    use sqlx::types::Json as SqlxJson;
    use uuid::Uuid;

    use super::{bounded_context, bounded_rewind_preview, post_runtime_control, ControlRunRow};
    use crate::company_os::runtime_control_protocol::{
        ControlAuthentication, ControlOperation, ControlPrincipal, ControlRequest,
        RUNTIME_CONTROL_SCHEMA_V1,
    };
    use crate::console::ConsoleState;

    struct Fixture {
        company_id: Uuid,
        task_id: Uuid,
        run_id: Uuid,
        headers: HeaderMap,
        admission: super::super::http_api::VerifiedMutationAdmission,
    }

    async fn seed_fixture(pool: &sqlx::PgPool, slug: &str) -> Fixture {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,'Runtime control') RETURNING id",
        )
        .bind(slug)
        .fetch_one(pool)
        .await
        .expect("seed company");
        let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Controlled task','in_progress',1) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .expect("seed task");
        let meta = json!({
            // The trigger added in 20260727010000 refuses a task-bound running
            // row on an unregistered lane ('claude' here) unless it declares
            // itself observational. This fixture only needs a run to hang HTTP
            // control assertions on, so 'none' is the honest declaration.
            "task_lifecycle_authority": "none",
            "execution_mode": "attended",
            "host_model_binding": {
                "schema": "hsm.company_os.host_model_binding.v1",
                "provider": "claude",
                "model": "claude-sonnet-5",
                "effective_model": "claude-sonnet-5",
                "source": "claude_host",
                "attestation": {"authority": "claude", "reference": "sha256:fixture"},
                "fallback_policy": "deny",
                "requested_model": "claude-sonnet-5"
            },
            "provider": "claude",
            "model": "claude-sonnet-5",
            "effective_model": "claude-sonnet-5",
            "model_source": "claude_host",
            "execution_envelope": {
                "schema": "hsm.company_os.execution_envelope.v1",
                "runtime_surface": "company_os_worker",
                "context_digest": "sha256:context",
                "prompt_digest": "sha256:prompt",
                "context_prefix": "must-not-be-returned"
            },
            "api_key": "must-not-be-returned"
        });
        let run_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,task_id,status,external_system,meta) VALUES($1,$2,'running','claude',$3) RETURNING id",
        )
        .bind(company_id)
        .bind(task_id)
        .bind(SqlxJson(meta))
        .fetch_one(pool)
        .await
        .expect("seed run");
        let grantor_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'control-root','owner','active') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .expect("seed grantor");
        let principal_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'control-operator','worker','active') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .expect("seed principal");
        let token = format!("hsmp_runtime_control_{}", Uuid::new_v4().simple());
        sqlx::query(
            "INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,'control-operator',$2,'control-root','company_agent',$3)",
        )
        .bind(company_id)
        .bind(super::super::work_package_governance::hash_principal_token(&token))
        .bind(principal_id)
        .execute(pool)
        .await
        .expect("seed principal token");
        sqlx::query(
            r#"INSERT INTO company_delegations
               (company_id,grantor,grantee,action_scope,expires_at,
                grantor_kind,grantor_id,grantee_kind,grantee_id)
               VALUES ($1,'control-root','control-operator',$2,now()+interval '1 hour',
                       'company_agent',$3,'company_agent',$4)"#,
        )
        .bind(company_id)
        .bind(super::super::work_package_governance::SCOPE_TASKS)
        .bind(grantor_id)
        .bind(principal_id)
        .execute(pool)
        .await
        .expect("seed delegation");
        let mut headers = HeaderMap::new();
        headers.insert(
            super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            token.parse().expect("token header"),
        );
        Fixture {
            company_id,
            task_id,
            run_id,
            headers,
            admission: super::super::http_api::VerifiedMutationAdmission {
                company_id,
                actor: "control-operator".into(),
                platform_authority: false,
            },
        }
    }

    fn request(run_id: Uuid, operation: ControlOperation, idempotency_key: &str) -> ControlRequest {
        let now = chrono::Utc::now().timestamp_millis();
        let capability = operation.clone().capability().to_string();
        let mut request = ControlRequest {
            schema: RUNTIME_CONTROL_SCHEMA_V1.into(),
            request_id: Uuid::new_v4(),
            run_id,
            operation,
            idempotency_key: idempotency_key.into(),
            principal: ControlPrincipal {
                subject: "control-operator".into(),
                authority: "company_os".into(),
                capability,
            },
            authentication: ControlAuthentication {
                scheme: "verified_mutation_admission".into(),
                key_id: "principal-token".into(),
                proof: "transport-bound-proof".into(),
                request_digest: None,
                issued_at_ms: now - 1_000,
                expires_at_ms: now + 60_000,
            },
            payload: json!({}),
        };
        request.authentication.request_digest = Some(request.request_digest());
        request
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn unsupported_control_is_refused_receipted_and_idempotent(pool: sqlx::PgPool) {
        let fixture = seed_fixture(&pool, "runtime-control-refusal").await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-runtime-control-refusal"),
            Some(pool.clone()),
        );
        let mut body = request(fixture.run_id, ControlOperation::SetModel, "set-model-once");
        body.payload = json!({
            "host_model_binding": {
                "schema": "hsm.company_os.host_model_binding.v1",
                "provider": "claude",
                "model": "claude-opus-5",
                "effective_model": "claude-opus-5",
                "source": "claude_host",
                "attestation": {"authority": "claude", "reference": "sha256:control"},
                "fallback_policy": "deny",
                "requested_model": "claude-opus-5"
            }
        });
        body.authentication.request_digest = Some(body.request_digest());

        let first = post_runtime_control(
            State(state.clone()),
            Path((fixture.company_id, fixture.run_id)),
            fixture.headers.clone(),
            Extension(fixture.admission.clone()),
            Json(body.clone()),
        )
        .await
        .expect("typed refusal")
        .0;
        assert!(!first.accepted);
        assert_eq!(first.status, "refused");
        assert_eq!(
            first.error_code.as_deref(),
            Some("no_live_control_executor")
        );
        assert!(first.receipt_event_id.is_some());

        let replay = post_runtime_control(
            State(state),
            Path((fixture.company_id, fixture.run_id)),
            fixture.headers,
            Extension(fixture.admission),
            Json(body),
        )
        .await
        .expect("idempotent replay")
        .0;
        assert_eq!(replay, first);

        let event_count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM run_execution_events WHERE company_id=$1 AND run_id=$2 AND event_type='runtime_control_receipt'",
        )
        .bind(fixture.company_id)
        .bind(fixture.run_id)
        .fetch_one(&pool)
        .await
        .expect("count control receipts");
        assert_eq!(event_count, 1);
        let idempotency_count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM request_idempotency WHERE company_id=$1 AND scope='runtime_control' AND idempotency_key='set-model-once'",
        )
        .bind(fixture.company_id)
        .fetch_one(&pool)
        .await
        .expect("count idempotency records");
        assert_eq!(idempotency_count, 1);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn interrupt_control_requests_live_cancellation_and_receipts_it(pool: sqlx::PgPool) {
        let fixture = seed_fixture(&pool, "runtime-control-interrupt").await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-runtime-control-interrupt"),
            Some(pool.clone()),
        );
        let cancelled = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let cancelled_for_callback = cancelled.clone();
        let (_session, _rx) = super::super::run_steer::register_with_cancel(
            fixture.run_id,
            true,
            std::sync::Arc::new(move || {
                !cancelled_for_callback.swap(true, std::sync::atomic::Ordering::AcqRel)
            }),
        );
        let body = request(
            fixture.run_id,
            ControlOperation::Interrupt,
            "interrupt-once",
        );
        let response = post_runtime_control(
            State(state.clone()),
            Path((fixture.company_id, fixture.run_id)),
            fixture.headers.clone(),
            Extension(fixture.admission.clone()),
            Json(body.clone()),
        )
        .await
        .expect("live interrupt request")
        .0;
        assert!(response.accepted);
        assert_eq!(response.status, "requested");
        assert_eq!(response.payload["effect"], "cancellation_requested");
        assert!(cancelled.load(std::sync::atomic::Ordering::Acquire));
        assert!(response.receipt_event_id.is_some());

        let replay = post_runtime_control(
            State(state),
            Path((fixture.company_id, fixture.run_id)),
            fixture.headers,
            Extension(fixture.admission),
            Json(body),
        )
        .await
        .expect("idempotent live interrupt replay")
        .0;
        assert_eq!(
            replay, response,
            "the first response must exactly match its durable replay"
        );

        let governance_count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='agent_run.runtime_control' AND subject_id=$2",
        )
        .bind(fixture.company_id)
        .bind(fixture.run_id.to_string())
        .fetch_one(&pool)
        .await
        .expect("count runtime-control governance receipts");
        assert_eq!(governance_count, 1);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn interrupt_live_delivery_failure_keeps_durable_cancel_intent(pool: sqlx::PgPool) {
        let fixture = seed_fixture(&pool, "runtime-control-live-failure").await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-runtime-control-live-failure"),
            Some(pool.clone()),
        );
        let (_session, _rx) = super::super::run_steer::register_with_cancel(
            fixture.run_id,
            true,
            std::sync::Arc::new(|| false),
        );

        let response = post_runtime_control(
            State(state),
            Path((fixture.company_id, fixture.run_id)),
            fixture.headers,
            Extension(fixture.admission),
            Json(request(
                fixture.run_id,
                ControlOperation::Interrupt,
                "interrupt-live-failure",
            )),
        )
        .await
        .expect("durable cancel despite live delivery failure")
        .0;

        assert!(response.accepted);
        assert_eq!(response.payload["delivery"], "durable");
        assert_eq!(response.payload["live_delivery_after_commit"], true);
        let (requested_at, requested_by): (Option<chrono::DateTime<chrono::Utc>>, Option<String>) =
            sqlx::query_as(
                "SELECT cancel_requested_at, cancel_requested_by FROM agent_runs WHERE id=$1",
            )
            .bind(fixture.run_id)
            .fetch_one(&pool)
            .await
            .expect("read committed cancel intent");
        assert!(requested_at.is_some());
        assert_eq!(requested_by.as_deref(), Some("control-operator"));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn governance_receipt_failure_rolls_back_runtime_control(pool: sqlx::PgPool) {
        let fixture = seed_fixture(&pool, "runtime-control-receipt-rollback").await;
        sqlx::raw_sql(
            r#"CREATE FUNCTION fail_runtime_control_governance_receipt() RETURNS trigger
               LANGUAGE plpgsql AS $$
               BEGIN
                 IF NEW.action = 'agent_run.runtime_control' THEN
                   RAISE EXCEPTION 'forced runtime-control governance receipt failure';
                 END IF;
                 RETURN NEW;
               END;
               $$;
               CREATE TRIGGER fail_runtime_control_governance_receipt
               BEFORE INSERT ON governance_events_stored
               FOR EACH ROW EXECUTE FUNCTION fail_runtime_control_governance_receipt();"#,
        )
        .execute(&pool)
        .await
        .expect("install runtime-control receipt failure trigger");
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-runtime-control-receipt-rollback"),
            Some(pool.clone()),
        );

        let error = post_runtime_control(
            State(state),
            Path((fixture.company_id, fixture.run_id)),
            fixture.headers,
            Extension(fixture.admission),
            Json(request(
                fixture.run_id,
                ControlOperation::Interrupt,
                "interrupt-receipt-must-commit",
            )),
        )
        .await
        .expect_err("governance receipt failure must fail the control mutation");
        assert_eq!(error.0, axum::http::StatusCode::INTERNAL_SERVER_ERROR);

        let cancel_requested_at: Option<chrono::DateTime<chrono::Utc>> = sqlx::query_scalar(
            "SELECT cancel_requested_at FROM agent_runs WHERE company_id=$1 AND id=$2",
        )
        .bind(fixture.company_id)
        .bind(fixture.run_id)
        .fetch_one(&pool)
        .await
        .expect("read cancel intent after receipt failure");
        assert!(
            cancel_requested_at.is_none(),
            "cancel intent must roll back with its governance receipt"
        );
        let event_count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM run_execution_events WHERE company_id=$1 AND run_id=$2 AND event_type='runtime_control_receipt'",
        )
        .bind(fixture.company_id)
        .bind(fixture.run_id)
        .fetch_one(&pool)
        .await
        .expect("count rolled-back runtime-control events");
        assert_eq!(event_count, 0);
        let idempotency_count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM request_idempotency WHERE company_id=$1 AND scope='runtime_control' AND idempotency_key='interrupt-receipt-must-commit'",
        )
        .bind(fixture.company_id)
        .fetch_one(&pool)
        .await
        .expect("count rolled-back runtime-control idempotency rows");
        assert_eq!(idempotency_count, 0);
    }

    /// The bead this closes: an interrupt that reaches a host without the live
    /// session used to be refused. Now it is recorded on the run row and
    /// reported as `durable`, and a repeat is idempotent.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn interrupt_without_a_live_session_is_recorded_durably_it(pool: sqlx::PgPool) {
        let fixture = seed_fixture(&pool, "runtime-control-durable-interrupt").await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-runtime-control-durable-interrupt"),
            Some(pool.clone()),
        );
        let response = post_runtime_control(
            State(state.clone()),
            Path((fixture.company_id, fixture.run_id)),
            fixture.headers.clone(),
            Extension(fixture.admission.clone()),
            Json(request(
                fixture.run_id,
                ControlOperation::Interrupt,
                "interrupt-durable-1",
            )),
        )
        .await
        .expect("durable interrupt request")
        .0;
        assert!(response.accepted, "{:?}", response.payload);
        assert_eq!(response.payload["effect"], "cancellation_requested");
        assert_eq!(response.payload["delivery"], "durable");
        assert_eq!(response.payload["first_request"], true);

        let (requested_at, requested_by): (Option<chrono::DateTime<chrono::Utc>>, Option<String>) =
            sqlx::query_as(
                "SELECT cancel_requested_at, cancel_requested_by FROM agent_runs WHERE id=$1",
            )
            .bind(fixture.run_id)
            .fetch_one(&pool)
            .await
            .expect("read cancel intent");
        assert!(requested_at.is_some(), "cancel intent must be durable");
        assert_eq!(
            requested_by.as_deref(),
            Some(fixture.admission.actor.as_str())
        );

        let repeat = post_runtime_control(
            State(state),
            Path((fixture.company_id, fixture.run_id)),
            fixture.headers,
            Extension(fixture.admission),
            Json(request(
                fixture.run_id,
                ControlOperation::Interrupt,
                "interrupt-durable-2",
            )),
        )
        .await
        .expect("repeat interrupt request")
        .0;
        assert!(repeat.accepted);
        assert_eq!(repeat.payload["first_request"], false);
        let (still_requested_at,): (Option<chrono::DateTime<chrono::Utc>>,) =
            sqlx::query_as("SELECT cancel_requested_at FROM agent_runs WHERE id=$1")
                .bind(fixture.run_id)
                .fetch_one(&pool)
                .await
                .expect("re-read cancel intent");
        assert_eq!(
            still_requested_at, requested_at,
            "a repeat must not restamp"
        );
    }

    /// Review finding X1: cancelling a parent run must reach its bound
    /// subagent child in the same transaction, and the receipt names it.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn interrupt_cascades_to_a_bound_subagent_child_run(pool: sqlx::PgPool) {
        let fixture = seed_fixture(&pool, "runtime-control-cascade").await;
        let child_task: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Child task','in_progress',2) RETURNING id",
        )
        .bind(fixture.company_id)
        .fetch_one(&pool)
        .await
        .expect("seed child task");
        let child_run: Uuid = sqlx::query_scalar(
            r#"INSERT INTO agent_runs(company_id,task_id,status,external_system,meta)
               VALUES($1,$2,'running','claude','{"task_lifecycle_authority":"none"}'::jsonb)
               RETURNING id"#,
        )
        .bind(fixture.company_id)
        .bind(child_task)
        .fetch_one(&pool)
        .await
        .expect("seed child run");
        sqlx::query(
            r#"INSERT INTO company_os_subagent_spawns
               (company_id,parent_run_id,parent_task_id,root_run_id,spawn_depth,role,directive,
                spawn_key,actor,child_task_id,child_run_id,dispatch_generation,state,
                dispatch_started_at,bound_at)
               VALUES($1,$2,$3,$2,1,'worker','child work',$4,'fixture',$5,$6,
                      gen_random_uuid(),'bound',now(),now())"#,
        )
        .bind(fixture.company_id)
        .bind(fixture.run_id)
        .bind(fixture.task_id)
        .bind(format!("sha256:{}", "b".repeat(64)))
        .bind(child_task)
        .bind(child_run)
        .execute(&pool)
        .await
        .expect("seed bound spawn");
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-runtime-control-cascade"),
            Some(pool.clone()),
        );

        let response = post_runtime_control(
            State(state),
            Path((fixture.company_id, fixture.run_id)),
            fixture.headers,
            Extension(fixture.admission),
            Json(request(
                fixture.run_id,
                ControlOperation::Interrupt,
                "interrupt-cascade-1",
            )),
        )
        .await
        .expect("interrupt parent")
        .0;
        assert!(response.accepted, "{:?}", response.payload);
        assert_eq!(response.payload["cascaded_run_ids"], json!([child_run]));

        let child_requested: bool = sqlx::query_scalar(
            "SELECT cancel_requested_at IS NOT NULL FROM agent_runs WHERE id=$1",
        )
        .bind(child_run)
        .fetch_one(&pool)
        .await
        .expect("read child cancel intent");
        assert!(child_requested, "the child run carries the parent's cancel");
        let receipt: SqlxJson<Value> = sqlx::query_scalar(
            "SELECT payload->'cascaded_run_ids' FROM governance_events WHERE company_id=$1 AND action='agent_run.runtime_control' AND subject_id=$2",
        )
        .bind(fixture.company_id)
        .bind(fixture.run_id.to_string())
        .fetch_one(&pool)
        .await
        .expect("read governed receipt");
        assert_eq!(receipt.0, json!([child_run]));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn interrupt_on_a_finished_run_is_refused_without_stamping_intent_it(pool: sqlx::PgPool) {
        let fixture = seed_fixture(&pool, "runtime-control-finished-interrupt").await;
        sqlx::query("UPDATE agent_runs SET status='success', finished_at=now() WHERE id=$1")
            .bind(fixture.run_id)
            .execute(&pool)
            .await
            .expect("finish run");
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-runtime-control-finished-interrupt"),
            Some(pool.clone()),
        );
        let response = post_runtime_control(
            State(state),
            Path((fixture.company_id, fixture.run_id)),
            fixture.headers,
            Extension(fixture.admission),
            Json(request(
                fixture.run_id,
                ControlOperation::Interrupt,
                "interrupt-finished",
            )),
        )
        .await
        .expect("refused interrupt still answers")
        .0;
        assert!(!response.accepted);
        assert_eq!(response.error_code.as_deref(), Some("run_not_running"));
        let (requested_at,): (Option<chrono::DateTime<chrono::Utc>>,) =
            sqlx::query_as("SELECT cancel_requested_at FROM agent_runs WHERE id=$1")
                .bind(fixture.run_id)
                .fetch_one(&pool)
                .await
                .expect("read cancel intent");
        assert!(requested_at.is_none());
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn inspect_context_returns_only_bounded_server_owned_context(pool: sqlx::PgPool) {
        let fixture = seed_fixture(&pool, "runtime-control-context").await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-runtime-control-context"),
            Some(pool.clone()),
        );
        let response = post_runtime_control(
            State(state),
            Path((fixture.company_id, fixture.run_id)),
            fixture.headers,
            Extension(fixture.admission),
            Json(request(
                fixture.run_id,
                ControlOperation::InspectContext,
                "inspect-context-once",
            )),
        )
        .await
        .expect("context inspection")
        .0;

        assert!(response.accepted);
        assert_eq!(response.status, "completed");
        assert_eq!(response.payload["run_status"], "running");
        assert_eq!(response.payload["task_id"], fixture.task_id.to_string());
        assert_eq!(response.payload["context_digest"], "sha256:context");
        assert_eq!(response.payload["prompt_digest"], "sha256:prompt");
        let serialized = serde_json::to_string(&response).expect("serialize response");
        assert!(!serialized.contains("must-not-be-returned"));
        assert!(response.receipt_event_id.is_some());
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn embedded_principal_must_match_verified_transport_principal(pool: sqlx::PgPool) {
        let fixture = seed_fixture(&pool, "runtime-control-principal-binding").await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-runtime-control-principal-binding"),
            Some(pool.clone()),
        );
        let mut body = request(
            fixture.run_id,
            ControlOperation::InspectContext,
            "forged-principal",
        );
        body.principal.subject = "another-operator".into();

        let error = post_runtime_control(
            State(state),
            Path((fixture.company_id, fixture.run_id)),
            fixture.headers,
            Extension(fixture.admission),
            Json(body),
        )
        .await
        .expect_err("embedded principal mismatch must fail closed");
        assert_eq!(error.0, axum::http::StatusCode::FORBIDDEN);
        let event_count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM run_execution_events WHERE company_id=$1 AND run_id=$2 AND event_type='runtime_control_receipt'",
        )
        .bind(fixture.company_id)
        .bind(fixture.run_id)
        .fetch_one(&pool)
        .await
        .expect("count refused receipts");
        assert_eq!(event_count, 0);
    }

    #[test]
    fn bounded_context_exposes_component_accounting_without_raw_context() {
        let run_id = Uuid::new_v4();
        let row = ControlRunRow {
            task_id: Some(Uuid::new_v4()),
            external_system: "claude".into(),
            status: "running".into(),
            cancel_requested_at: None,
            meta: SqlxJson(json!({
                "execution_envelope": {
                    "context_digest": "sha256:context",
                    "prompt_digest": "sha256:prompt",
                    "system_prompt": {"digest": "sha256:system", "token_count": 12, "bytes": 80, "content": "must-not-leak"},
                    "tools": {"digest": "sha256:tools", "item_count": 3, "token_count": 22},
                    "deferred_tools": {"item_count": 1, "token_count": 4},
                    "memory": {"item_count": 5, "token_count": 31},
                    "messages": {"item_count": 7, "token_count": 90},
                    "attachments": {"item_count": 2, "bytes": 400},
                    "model_window": 128000,
                    "reserved_output_budget": 4096,
                    "compaction": {"state": "not_needed", "kept_messages": 7}
                }
            })),
        };

        let value = bounded_context(run_id, &row);
        assert_eq!(value["context"]["system_prompt"]["digest"], "sha256:system");
        assert_eq!(value["context"]["system_prompt"]["token_count"], 12);
        assert_eq!(value["context"]["tools"]["item_count"], 3);
        assert_eq!(value["context"]["messages"]["token_count"], 90);
        assert_eq!(value["context"]["model_window"], 128000);
        assert_eq!(value["context"]["reserved_output_budget"], 4096);
        assert_eq!(value["context"]["compaction"]["state"], "not_needed");
        let serialized = serde_json::to_string(&value).expect("serialize bounded context");
        assert!(!serialized.contains("must-not-leak"));
    }

    #[test]
    fn rewind_preview_is_read_only_and_contains_only_opaque_candidates() {
        let row = ControlRunRow {
            task_id: None,
            external_system: "claude".into(),
            status: "running".into(),
            cancel_requested_at: None,
            meta: SqlxJson(json!({
                "checkpoint_refs": ["checkpoint-secret"],
                "vcs_rewind_points": [{"snapshot_id":"snap-1", "phase_boundary":"tool_complete", "content_digest":"sha256:content", "workspace_path":"must-not-leak"}]
            })),
        };
        let run_id = Uuid::new_v4();
        let preview = bounded_rewind_preview(run_id, &row);
        assert_eq!(preview["schema"], "hsm.company_os.rewind_preview.v1");
        assert_eq!(preview["run_id"], run_id.to_string());
        assert_eq!(preview["available"], true);
        assert!(preview["preview_id"]
            .as_str()
            .is_some_and(|id: &str| id.starts_with("rewind-preview:")));
        assert_eq!(preview["points"]["checkpoint_refs"][0]["present"], true);
        let serialized = serde_json::to_string(&preview).expect("serialize rewind preview");
        assert!(!serialized.contains("checkpoint-secret"));
        assert!(!serialized.contains("must-not-leak"));
    }

    fn model_control_row(meta: Value, external_system: &str) -> ControlRunRow {
        ControlRunRow {
            task_id: None,
            external_system: external_system.into(),
            status: "running".into(),
            cancel_requested_at: None,
            meta: SqlxJson(meta),
        }
    }

    fn claude_binding(model: &str) -> Value {
        serde_json::to_value(
            super::super::host_model_binding::HostModelBinding::host_selected(
                super::super::host_model_binding::SOURCE_CLAUDE_HOST,
                "claude",
                model,
                "sha256:model-change-test",
            )
            .expect("test Claude host binding"),
        )
        .expect("serialize test Claude host binding")
    }

    #[test]
    fn model_change_refuses_when_the_current_run_has_no_host_authority() {
        let row = model_control_row(json!({"execution_mode": "attended"}), "claude");
        let error = super::validate_model_change_authority(&row, &claude_binding("claude-opus-5"))
            .expect_err("a model change cannot repair a model-free run");
        assert_eq!(error.0, axum::http::StatusCode::CONFLICT);
        assert_eq!(error.1["error"], "runtime_control_model_authority_missing");
    }

    #[test]
    fn model_change_refuses_a_binding_from_a_different_host_authority() {
        let row = model_control_row(
            json!({
                "execution_mode": "attended",
                "host_model_binding": claude_binding("claude-sonnet-5"),
            }),
            "claude",
        );
        let codex = serde_json::to_value(
            super::super::host_model_binding::HostModelBinding::host_selected(
                super::super::host_model_binding::SOURCE_CODEX_HOST,
                "codex",
                "gpt-5-codex",
                "sha256:model-change-codex",
            )
            .expect("test Codex host binding"),
        )
        .expect("serialize test Codex host binding");
        let error = super::validate_model_change_authority(&row, &codex)
            .expect_err("a Claude run cannot accept a Codex model change");
        assert_eq!(error.0, axum::http::StatusCode::CONFLICT);
        assert_eq!(
            error.1["error"],
            "runtime_control_model_authority_contradiction"
        );
    }

    #[test]
    fn model_change_accepts_a_new_model_from_the_same_host_for_the_next_turn() {
        let row = model_control_row(
            json!({
                "execution_mode": "attended",
                "host_model_binding": claude_binding("claude-sonnet-5"),
            }),
            "claude",
        );
        let requested = claude_binding("claude-opus-5");
        let accepted = super::validate_model_change_authority(&row, &requested)
            .expect("same-host model change is a valid next-turn request");
        assert_eq!(accepted.effective_model, "claude-opus-5");
        assert_eq!(
            accepted.source,
            super::super::host_model_binding::SOURCE_CLAUDE_HOST
        );
        assert_eq!(
            row.meta.0[super::super::host_model_binding::HOST_MODEL_BINDING_META_KEY]
                ["effective_model"],
            "claude-sonnet-5",
            "validation must not mutate the immutable current-run binding"
        );
    }
}
