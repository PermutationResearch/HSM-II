//! Online authorization and settlement for native actions in governed runs.
//!
//! A signed run grant is an eligibility ceiling, not an offline permit. Every
//! intercepted native action is re-authorized against the live tenant,
//! principal, run, revocation state, approval policy, and grant bounds. Only
//! bounded metadata and digests are written to `governance_events`.

mod identity;
mod mcp_transport;
mod refusal;
mod session_credential;
pub(crate) use refusal::record_bound_mcp_refusal;

use axum::{
    extract::{Extension, Path, State},
    http::{HeaderMap, Method, StatusCode},
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{types::Json as SqlxJson, Row};
use uuid::Uuid;

use company_os_run_capability::{
    canonical_world_tool_name, eligible_native_action, native_action_binding_digest, sha256_digest,
    BaselineDecision, EligibleNativeAction as EligibleAction, NativeActionIntent, ACTION_SCHEMA,
};

use crate::console::ConsoleState;

use super::run_capability_grant::{
    verify_encoded_run_capability_grant_from_environment,
    verify_encoded_run_capability_grant_signature_from_environment, RunCapabilityClaims,
};

const RECEIPT_SUBJECT: &str = "run_capability_action";
pub(crate) const RUN_CAPABILITY_GRANT_HEADER: &str = "x-hsm-run-capability-grant";
pub(crate) const RUN_CAPABILITY_SIGNATURE_HEADER: &str = "x-hsm-run-capability-signature";
const RUN_ACTION_ID_HEADER: &str = "x-hsm-run-action-id";
const RUN_TOOL_NAME_HEADER: &str = "x-hsm-run-tool-name";

/// Identity derived from a signature- and ledger-validated broker action.
#[derive(Clone, Debug)]
pub(crate) struct VerifiedBoundMcpContext {
    pub company_id: Uuid,
    pub run_id: Uuid,
    pub task_id: Option<Uuid>,
}

/// An ordinary MCP HTTP request carries the exact allowed action and grant.
/// Check both again at the host boundary immediately before its route runs.
pub(crate) async fn validate_bound_mcp_request(
    state: &ConsoleState,
    headers: &HeaderMap,
    method: &Method,
    path: &str,
) -> Result<Option<VerifiedBoundMcpContext>, (StatusCode, Json<Value>)> {
    if capability_path_identity(path).is_some() {
        return Ok(None);
    }
    let bound = [
        RUN_CAPABILITY_GRANT_HEADER,
        RUN_CAPABILITY_SIGNATURE_HEADER,
        RUN_ACTION_ID_HEADER,
        RUN_TOOL_NAME_HEADER,
    ]
    .iter()
    .any(|name| headers.contains_key(*name));
    if !bound {
        return Ok(None);
    }
    let field = |name: &str| {
        headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .map(str::trim)
            .filter(|value| !value.is_empty())
    };
    let payload = field(RUN_CAPABILITY_GRANT_HEADER).ok_or_else(|| {
        error(
            StatusCode::UNAUTHORIZED,
            "run_capability_http_binding_missing",
            "missing run grant",
        )
    })?;
    let signature = field(RUN_CAPABILITY_SIGNATURE_HEADER).ok_or_else(|| {
        error(
            StatusCode::UNAUTHORIZED,
            "run_capability_http_binding_missing",
            "missing run signature",
        )
    })?;
    let action_id = field(RUN_ACTION_ID_HEADER)
        .and_then(|value| Uuid::parse_str(value).ok())
        .ok_or_else(|| {
            error(
                StatusCode::UNAUTHORIZED,
                "run_capability_http_binding_missing",
                "missing action id",
            )
        })?;
    let tool_name = field(RUN_TOOL_NAME_HEADER).ok_or_else(|| {
        error(
            StatusCode::UNAUTHORIZED,
            "run_capability_http_binding_missing",
            "missing tool name",
        )
    })?;
    let claims =
        verify_encoded_run_capability_grant_from_environment(payload, signature, now_unix()?)
            .map_err(|message| {
                error(StatusCode::UNAUTHORIZED, "run_capability_invalid", message)
            })?;
    let signed_tool = claims
        .mcp_tools
        .iter()
        .any(|tool| canonical_world_tool_name(tool) == canonical_world_tool_name(tool_name));
    let required_scope = mcp_transport::required_scope(method, path, tool_name);
    let transport_allowed = path.starts_with("/api/company/")
        && required_scope
            .is_some_and(|required| claims.scopes.iter().any(|scope| scope == required));
    // A human one-shot approval can admit an exact tool outside the signed
    // ceiling, but it never changes the grant's HTTP transport scope.
    if !signed_tool && !transport_allowed {
        return Err(error(
            StatusCode::FORBIDDEN,
            "run_capability_http_action",
            "request tool is outside the signed grant",
        ));
    }
    if !transport_allowed {
        return Err(error(
            StatusCode::FORBIDDEN,
            "run_capability_http_scope",
            "MCP run scope is invalid",
        ));
    }
    if let Some(company) = path
        .strip_prefix("/api/company/companies/")
        .and_then(|tail| tail.split('/').next())
    {
        if Uuid::parse_str(company).ok() != Some(claims.company_id) {
            return Err(error(
                StatusCode::FORBIDDEN,
                "run_capability_http_company",
                "request company differs from run grant",
            ));
        }
    }
    let pool = state.company_db.as_ref().ok_or_else(super::no_db)?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, claims.company_id)
        .await
        .map_err(|failure| {
            error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "run_capability_http_database",
                failure.to_string(),
            )
        })?;
    validate_live_grant_tx(
        &mut tx,
        claims.company_id,
        claims.run_id,
        payload,
        signature,
        true,
    )
    .await?;
    let receipt = sqlx::query(
        "SELECT id,payload FROM governance_events WHERE company_id=$1 AND action='run_capability_action_allowed' AND subject_type='run_capability_action' AND subject_id=$2 AND NOT EXISTS (SELECT 1 FROM governance_events settled WHERE settled.company_id=$1 AND settled.action='run_capability_action_settled' AND settled.subject_type='run_capability_action' AND settled.subject_id=$2) ORDER BY created_at DESC,id DESC LIMIT 1"
    ).bind(claims.company_id).bind(action_id.to_string())
        .fetch_optional(&mut *tx).await
        .map_err(|failure| error(StatusCode::INTERNAL_SERVER_ERROR, "run_capability_http_receipt", failure.to_string()))?;
    let receipt = receipt.ok_or_else(|| {
        error(
            StatusCode::FORBIDDEN,
            "run_capability_http_action",
            "action was not authorized",
        )
    })?;
    let receipt_id: Uuid = receipt.get("id");
    let receipt: SqlxJson<Value> = receipt.get("payload");
    if receipt.0.get("kind").and_then(Value::as_str) != Some("mcp")
        || receipt.0.get("grant_id").and_then(Value::as_str)
            != Some(claims.grant_id.to_string().as_str())
        || receipt.0.get("run_id").and_then(Value::as_str)
            != Some(claims.run_id.to_string().as_str())
        || receipt.0.get("tool_name").and_then(Value::as_str) != Some(tool_name)
    {
        return Err(error(
            StatusCode::FORBIDDEN,
            "run_capability_http_action",
            "action receipt contradicts request",
        ));
    }
    if !signed_tool {
        // Trust the consumption link created by consume_one_shot_grant in
        // the same transaction as this allowed receipt, not a JSON flag.
        let consumed_approval: bool = sqlx::query_scalar(
            r#"SELECT EXISTS (
                SELECT 1 FROM company_approval_requests approval
                JOIN governance_events allowed ON allowed.id=approval.consumed_receipt_id
                WHERE approval.company_id=$1 AND allowed.company_id=$1 AND allowed.id=$2
                  AND allowed.action='run_capability_action_allowed'
                  AND allowed.subject_type='run_capability_action' AND allowed.subject_id=$3
                  AND approval.action_type='native_action' AND approval.status='consumed'
                  AND approval.consumed_at IS NOT NULL AND approval.decided_by<>$4
                  AND approval.id::text=allowed.payload#>>'{approval,approval_request_id}'
                  AND approval.subject_id=allowed.payload#>>'{approval,semantic_digest}'
                  AND approval.request_payload->>'semantic_digest'=approval.subject_id
                  AND approval.request_payload->>'schema'='hsm.company_os.native_action_approval_request.v1'
                  AND approval.request_payload->>'company_id'=approval.company_id::text
                  AND approval.request_payload->>'run_id'=allowed.payload->>'run_id'
                  AND approval.request_payload->>'principal'=$4
                  AND approval.request_payload->>'kind'='mcp'
                  AND approval.request_payload->>'tool_name'=allowed.payload->>'tool_name'
                  AND approval.decided_by=allowed.payload#>>'{approval,decided_by}'
                  AND allowed.payload#>>'{approval,source}'='native_action_doorbell'
                  AND allowed.payload#>>'{approval,one_shot}'='true'
            )"#,
        )
        .bind(claims.company_id)
        .bind(receipt_id)
        .bind(action_id.to_string())
        .bind(&claims.principal)
        .fetch_one(&mut *tx)
        .await
        .map_err(|failure| error(StatusCode::INTERNAL_SERVER_ERROR, "run_capability_http_receipt", failure.to_string()))?;
        if !consumed_approval {
            return Err(error(
                StatusCode::FORBIDDEN,
                "run_capability_http_action",
                "request tool is outside the signed grant and has no consumed exact approval",
            ));
        }
    }
    tx.commit().await.map_err(|failure| {
        error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "run_capability_http_commit",
            failure.to_string(),
        )
    })?;
    Ok(Some(VerifiedBoundMcpContext {
        company_id: claims.company_id,
        run_id: claims.run_id,
        task_id: claims.task_id,
    }))
}

// One-shot human approval doorbell (hsm-denial-one-shot-grant-dwsc). A
// require_approval authorization records a durable pending approval keyed to
// the exact semantic action; a separate human's decision mints a single-use,
// expiring grant that only the identical retried action can consume.
const DOORBELL_SCHEMA: &str = "hsm.company_os.native_action_approval_request.v1";
const DOORBELL_DECISION_SCHEMA: &str = "hsm.company_os.native_action_approval_decision.v1";
const DOORBELL_PENDING_TTL_SECONDS: i64 = 86_400;
const DOORBELL_GRANT_TTL_SECONDS: i64 = 900;
/// Native action kinds that change something or reach outside the workspace.
/// Once the run has read untrusted content (`run_untrusted_ingest`), these are
/// never auto-allowed by a preference or the role/risk default.
const TAINT_GATED_KINDS: [&str; 4] = ["file_write", "shell", "browser", "mcp"];
const TAINTED_RUN_ASK_REASON: &str =
    "the run has read untrusted input; a human must approve its mutating actions";

fn capability_path_identity(path: &str) -> Option<(Uuid, Uuid, bool)> {
    let segments = path.trim_matches('/').split('/').collect::<Vec<_>>();
    if segments.len() < 8
        || segments[0..3] != ["api", "company", "companies"]
        || segments[4] != "agent-runs"
        || segments[6] != "capability-actions"
    {
        return None;
    }
    let company_id = Uuid::parse_str(segments[3]).ok()?;
    let run_id = Uuid::parse_str(segments[5]).ok()?;
    let terminal_read = segments.len() == 9 && matches!(segments[8], "settle" | "status");
    let authorization = segments.len() == 8
        && matches!(
            segments[7],
            "authorize"
                | "events"
                | "finish"
                | "identity"
                | "session-credential"
                | "conversation"
                | "provider-evidence"
        );
    (authorization || terminal_read).then_some((company_id, run_id, terminal_read))
}

/// Accept the signed, non-delegable run grant as transport authority only for
/// its exact native-action endpoints. This keeps broad tenant transport and
/// principal tokens out of provider children while every online action remains
/// bound to one server-issued tenant/run/principal capability.
fn run_capability_transport_rejection(headers: &HeaderMap, path: &str) -> Option<&'static str> {
    let Some((company_id, run_id, terminal_read)) = capability_path_identity(path) else {
        return Some("not_capability_route");
    };
    let Some(payload) = headers
        .get(RUN_CAPABILITY_GRANT_HEADER)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty() && value.len() <= 65_536)
    else {
        return Some("missing_grant_header");
    };
    let Some(signature) = headers
        .get(RUN_CAPABILITY_SIGNATURE_HEADER)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| {
            value.len() == 86
                && value.chars().all(|character| {
                    character.is_ascii_alphanumeric() || matches!(character, '-' | '_')
                })
        })
    else {
        return Some("invalid_signature_header");
    };
    let claims = if terminal_read {
        verify_encoded_run_capability_grant_signature_from_environment(payload, signature).ok()
    } else {
        now_unix().ok().and_then(|now| {
            verify_encoded_run_capability_grant_from_environment(payload, signature, now).ok()
        })
    };
    let Some(claims) = claims else {
        return Some("grant_verification_failed");
    };
    if claims.company_id != company_id || claims.run_id != run_id || claims.delegable {
        return Some("identity_mismatch");
    }
    None
}

pub(crate) fn run_capability_transport_authorized(headers: &HeaderMap, path: &str) -> bool {
    match run_capability_transport_rejection(headers, path) {
        None => true,
        Some("not_capability_route") => false,
        Some(reason) => {
            tracing::warn!(reason, path, "run capability transport rejected");
            false
        }
    }
}

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route("/api/company/companies/:company_id/agent-runs/:run_id/capability-actions/identity", get(identity::identity))
        .route(
            "/api/company/companies/:company_id/agent-runs/:run_id/capability-actions/authorize",
            post(authorize_action),
        )
        .route(
            "/api/company/companies/:company_id/agent-runs/:run_id/capability-actions/session-credential",
            post(session_credential::session_credential),
        )
        .route(
            "/api/company/companies/:company_id/agent-runs/:run_id/capability-actions/:action_id/settle",
            post(settle_action),
        )
        .route(
            "/api/company/companies/:company_id/agent-runs/:run_id/capability-actions/:action_id/status",
            get(action_status),
        )
}

/// Operator-facing decisions on native-action approval doorbells. Kept off the
/// grant-transport paths so the normal mutation-admission middleware governs it.
pub fn approval_router() -> Router<ConsoleState> {
    Router::new().route(
        "/api/company/companies/:company_id/native-action-approvals/:approval_id/decision",
        post(decide_native_action_approval),
    )
}

#[derive(Debug, Deserialize)]
struct ActionApproval {
    binding_digest: String,
    decision: String,
    #[serde(default)]
    option_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct AuthorizeActionBody {
    schema: String,
    action_id: Uuid,
    grant_payload: String,
    grant_signature: String,
    kind: String,
    tool_name: String,
    #[serde(default)]
    targets: Vec<String>,
    #[serde(default)]
    command: Option<String>,
    #[serde(default)]
    egress_domain: Option<String>,
    #[serde(default)]
    risk_score: f64,
    #[serde(default)]
    approval: Option<ActionApproval>,
}

#[derive(Debug, Deserialize)]
struct SettleActionBody {
    schema: String,
    grant_payload: String,
    grant_signature: String,
    binding_digest: String,
    outcome: String,
    #[serde(default)]
    result_digest: Option<String>,
}

fn error(status: StatusCode, code: &str, message: impl Into<String>) -> (StatusCode, Json<Value>) {
    (
        status,
        Json(json!({ "error": code, "message": message.into() })),
    )
}

fn now_unix() -> Result<i64, (StatusCode, Json<Value>)> {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .map_err(|_| {
            error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "run_capability_clock_unavailable",
                "server clock cannot validate the run capability",
            )
        })
}

/// Content identity of a native action within one run: identical retried tool
/// calls share it even though each attempt mints a fresh `action_id`.
fn semantic_action_digest(company_id: Uuid, run_id: Uuid, body: &AuthorizeActionBody) -> String {
    super::event_signatures::payload_digest(&json!({
        "schema": "hsm.company_os.native_action_semantic_identity.v1",
        "company_id": company_id,
        "run_id": run_id,
        "kind": body.kind.trim().to_ascii_lowercase(),
        "tool_name": body.tool_name.trim(),
        "targets": body.targets,
        "command": body.command,
        "egress_domain": body.egress_domain,
        "risk_score": body.risk_score,
    }))
}

/// Operator-display truncation: control characters flattened, length capped.
fn bounded_display(value: &str, max: usize) -> String {
    value
        .chars()
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .take(max)
        .collect()
}

fn eligible_action(
    claims: &RunCapabilityClaims,
    body: &AuthorizeActionBody,
) -> Result<EligibleAction, String> {
    eligible_native_action(claims, &native_action_intent(body))
}

fn native_action_intent(body: &AuthorizeActionBody) -> NativeActionIntent {
    NativeActionIntent {
        action_id: body.action_id,
        kind: body.kind.clone(),
        tool_name: body.tool_name.clone(),
        targets: body.targets.clone(),
        command: body.command.clone(),
        egress_domain: body.egress_domain.clone(),
        risk_score: body.risk_score,
    }
}

fn action_digest(
    company_id: Uuid,
    run_id: Uuid,
    claims: &RunCapabilityClaims,
    body: &AuthorizeActionBody,
    eligible: &EligibleAction,
) -> String {
    native_action_binding_digest(
        company_id,
        run_id,
        claims.grant_id,
        &native_action_intent(body),
        eligible,
    )
}

fn risk_band(risk: f64) -> &'static str {
    if risk < 0.35 {
        "low"
    } else if risk < 0.70 {
        "medium"
    } else if risk < 0.90 {
        "high"
    } else {
        "critical"
    }
}

/// Derive the approval authority from the native effect, never from a field
/// supplied by the run. Unclassified MCP tools use the fail-closed class.
fn native_action_effect_class(kind: &str, tool_name: &str, command: Option<&str>) -> String {
    match kind {
        "file_read" => "read_only".to_string(),
        "file_write" => "file_modification".to_string(),
        "shell" => {
            let read_only = command.is_some_and(|command| {
                company_os_run_capability::shell_effect::classify(command).effect
                    == company_os_run_capability::shell_effect::ShellEffect::ReadOnly
            });
            if read_only {
                "read_only".to_string()
            } else {
                "code_execution".to_string()
            }
        }
        "browser" => "network_request".to_string(),
        // This signed native-action envelope carries a tool name but no MCP
        // argument object. Dynamic tools must stay fail-closed here: an empty
        // object makes http_request look like GET and env look read-only.
        "mcp"
            if matches!(
                tool_name.trim().to_ascii_lowercase().as_str(),
                "http" | "fetch" | "curl" | "http_request" | "env"
            ) =>
        {
            "unclassified_mutation".to_string()
        }
        "mcp" => crate::tools::ToolAnnotations::for_tool(tool_name, &json!({}))
            .effect
            .unwrap_or_else(|| "unclassified_mutation".to_string()),
        _ => "unclassified_mutation".to_string(),
    }
}

async fn explicit_preference_decision(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    principal: &str,
    claims: &RunCapabilityClaims,
    body: &AuthorizeActionBody,
    eligible: &EligibleAction,
) -> Result<Option<(BaselineDecision, String)>, (StatusCode, Json<Value>)> {
    let policy_version = claims.policy_version.as_deref().unwrap_or("run-grant-v1");
    let shape = json!({
        "version": "hsm.hitl-decision-shape.v1",
        "action_kind": eligible.action_kind,
        "risk_band": risk_band(eligible.effective_risk),
        "resource": format!("{}:{}", eligible.kind, body.tool_name.trim()),
        "scope": eligible.kind,
        "value_band": risk_band(eligible.effective_risk),
        "policy_version": policy_version,
    });
    let shape_digest = super::event_signatures::payload_digest(&shape);
    let preference = sqlx::query(
        r#"SELECT mode,risk_threshold
           FROM hitl_preferences
           WHERE company_id=$1 AND user_ref=$2 AND action_kind=$3
             AND decision_shape_hash=$4 AND shape_bound=true"#,
    )
    .bind(company_id)
    .bind(principal)
    .bind(eligible.action_kind)
    .bind(&shape_digest)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error_value| {
        error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "run_capability_preference_lookup_failed",
            error_value.to_string(),
        )
    })?;
    Ok(preference.map(|row| {
        let mode: String = row.get("mode");
        let threshold: f64 = row.get("risk_threshold");
        let decision = match mode.as_str() {
            "auto" => BaselineDecision::Allow,
            "always_ask" => BaselineDecision::Ask,
            _ if eligible.effective_risk < threshold => BaselineDecision::Allow,
            _ => BaselineDecision::Ask,
        };
        (
            decision,
            format!("explicit HITL preference mode={mode}, threshold={threshold:.2}"),
        )
    }))
}

fn receipt_payload(
    claims: &RunCapabilityClaims,
    body: &AuthorizeActionBody,
    eligible: &EligibleAction,
    digest: &str,
    decision: &str,
    reason: &str,
) -> Value {
    json!({
        "schema": "hsm.company_os.run_capability_action_receipt.v1",
        "grant_id": claims.grant_id,
        "run_id": claims.run_id,
        "task_id": claims.task_id,
        "action_id": body.action_id,
        "binding_digest": digest,
        "kind": eligible.kind,
        "action_kind": eligible.action_kind,
        "tool_name": body.tool_name.trim(),
        "target_digests": body.targets.iter().map(|target| sha256_digest(target)).collect::<Vec<_>>(),
        "command_digest": body.command.as_deref().map(sha256_digest),
        "egress_domain": body.egress_domain.as_deref().map(str::trim),
        "risk_score": eligible.effective_risk,
        "risk_ceiling": claims.risk_ceiling,
        "decision": decision,
        "reason": reason,
    })
}

/// Consume an approved one-shot grant for this exact semantic action, if one
/// exists. Returns the full allow response on consumption. Fails closed to
/// `None` (the normal Ask path) on any mismatch: no grant, expired grant, or a
/// grant whose approver is the acting principal itself.
#[allow(clippy::too_many_arguments)]
async fn consume_one_shot_grant(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    actor: &str,
    claims: &RunCapabilityClaims,
    body: &AuthorizeActionBody,
    eligible: &EligibleAction,
    digest: &str,
    semantic_digest: &str,
) -> Result<Option<Value>, (StatusCode, Json<Value>)> {
    let grant = sqlx::query(
        r#"SELECT id,decided_by,decided_at,request_payload FROM company_approval_requests
           WHERE company_id=$1 AND action_type='native_action' AND subject_id=$2
             AND status='approved' AND decided_by IS NOT NULL
             AND (expires_at IS NULL OR expires_at>clock_timestamp())
           FOR UPDATE"#,
    )
    .bind(company_id)
    .bind(semantic_digest)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error_value| {
        error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "native_action_grant_lookup_failed",
            error_value.to_string(),
        )
    })?;
    let Some(grant) = grant else {
        return Ok(None);
    };
    let decided_by: String = grant.get("decided_by");
    if decided_by.trim().eq_ignore_ascii_case(actor.trim()) {
        return Ok(None);
    }
    let approval_request_id: Uuid = grant.get("id");
    let request_payload = grant.get::<SqlxJson<Value>, _>("request_payload").0;
    let effect_class =
        native_action_effect_class(&eligible.kind, &body.tool_name, body.command.as_deref());
    let recorded_effect_class = request_payload.get("effect_class").and_then(Value::as_str);
    let derived_authority =
        super::agent_oversight::required_authority_for_effect_class(&effect_class);
    let recorded_authority = request_payload
        .get(super::agent_oversight::REQUIRED_AUTHORITY_KEY)
        .and_then(Value::as_str);
    let class_matches = recorded_effect_class == Some(effect_class.as_str())
        && derived_authority.is_none_or(|required| {
            recorded_authority.is_some_and(|declared| declared.eq_ignore_ascii_case(required))
        });
    let mut authority_payload = request_payload.clone();
    if let Some(required) = derived_authority {
        authority_payload[super::agent_oversight::REQUIRED_AUTHORITY_KEY] = json!(required);
    }
    let human_authority = if class_matches {
        super::tool_call_approvals::native_action_decider_authority_from_receipt_tx(
            tx,
            company_id,
            approval_request_id,
            &decided_by,
        )
        .await
        .map_err(|error_value| {
            error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "native_action_grant_authority_lookup_failed",
                error_value.to_string(),
            )
        })?
    } else {
        None
    };
    let authority_refusal = human_authority.as_ref().and_then(|authority| {
        super::tool_call_approvals::declared_authority_refusal(&authority.role, &authority_payload)
    });
    if !class_matches || human_authority.is_none() || authority_refusal.is_some() {
        sqlx::query(
            r#"UPDATE company_approval_requests
               SET status='expired',updated_at=clock_timestamp()
               WHERE company_id=$1 AND id=$2 AND status='approved'"#,
        )
        .bind(company_id)
        .bind(approval_request_id)
        .execute(&mut **tx)
        .await
        .map_err(|error_value| {
            error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "native_action_grant_authority_expire_failed",
                error_value.to_string(),
            )
        })?;
        insert_run_capability_action_receipt(
            tx,
            company_id,
            actor,
            "native_action_grant_refused_authority",
            body.action_id,
            json!({
                "schema":DOORBELL_DECISION_SCHEMA,
                "approval_request_id":approval_request_id,
                "semantic_digest":semantic_digest,
                "decided_by":decided_by,
                "reason":if !class_matches { "effect_authority_changed" } else if human_authority.is_none() { "human_membership_revoked_or_receipt_missing" } else { "required_authority_lost" },
                "requires_fresh_approval":true,
            }),
            "warning",
        )
        .await?;
        return Ok(None);
    }
    // For a tainted run, a grant is stale when it was decided before the run
    // first read untrusted content, or when the doorbell the person decided
    // never showed the taint. Expire it with a receipt so the action returns
    // to the doorbell, where a person decides again with the taint shown.
    let decided_at: Option<chrono::DateTime<chrono::Utc>> = grant.get("decided_at");
    let taint_shown = grant
        .get::<SqlxJson<Value>, _>("request_payload")
        .0
        .get("untrusted_input")
        .and_then(Value::as_bool)
        == Some(true);
    let sources = super::run_untrusted_ingest::untrusted_sources_tx(tx, company_id, claims.run_id)
        .await
        .map_err(|error_value| {
            error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "native_action_grant_taint_lookup_failed",
                error_value.to_string(),
            )
        })?;
    if let Some(tainted_at) = super::run_untrusted_ingest::earliest_seen(&sources) {
        let stale_reason = if decided_at.is_none_or(|decided_at| decided_at < tainted_at) {
            Some("grant_decided_before_untrusted_input")
        } else if !taint_shown {
            Some("grant_decided_without_untrusted_input_shown")
        } else {
            None
        };
        if let Some(stale_reason) = stale_reason {
            sqlx::query(
                r#"UPDATE company_approval_requests
                   SET status='expired',updated_at=clock_timestamp()
                   WHERE company_id=$1 AND id=$2"#,
            )
            .bind(company_id)
            .bind(approval_request_id)
            .execute(&mut **tx)
            .await
            .map_err(|error_value| {
                error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "native_action_grant_expire_failed",
                    error_value.to_string(),
                )
            })?;
            insert_run_capability_action_receipt(
                tx,
                company_id,
                actor,
                "native_action_grant_refused_stale_after_taint",
                body.action_id,
                json!({
                    "schema": DOORBELL_DECISION_SCHEMA,
                    "reason": stale_reason,
                    "approval_request_id": approval_request_id,
                    "semantic_digest": semantic_digest,
                    "binding_digest": digest,
                    "decided_by": decided_by,
                    "decided_at": decided_at,
                    "untrusted_since": tainted_at,
                    "untrusted_sources": super::run_untrusted_ingest::sources_payload(&sources),
                }),
                "warning",
            )
            .await?;
            return Ok(None);
        }
    }
    let reason = "exact action approved once by a separate human operator";
    let mut payload = receipt_payload(claims, body, eligible, digest, "allow", reason);
    payload["approval"] = json!({
        "approval_request_id": approval_request_id,
        "decided_by": decided_by,
        "human_authority": {
            "principal_token_id": human_authority.as_ref().expect("checked above").token_id,
            "membership_id": human_authority.as_ref().expect("checked above").membership_id,
            "human_identity_id": human_authority.as_ref().expect("checked above").human_identity_id,
            "role": human_authority.as_ref().expect("checked above").role,
        },
        "source": "native_action_doorbell",
        "one_shot": true,
        "semantic_digest": semantic_digest,
    });
    let receipt_id = insert_run_capability_action_receipt(
        tx,
        company_id,
        actor,
        "run_capability_action_allowed",
        body.action_id,
        payload,
        "info",
    )
    .await?;
    sqlx::query(
        r#"UPDATE company_approval_requests
           SET status='consumed',consumed_at=clock_timestamp(),
               consumed_receipt_id=$3,updated_at=clock_timestamp()
           WHERE company_id=$1 AND id=$2"#,
    )
    .bind(company_id)
    .bind(approval_request_id)
    .bind(receipt_id)
    .execute(&mut **tx)
    .await
    .map_err(|error_value| {
        error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "native_action_grant_consume_failed",
            error_value.to_string(),
        )
    })?;
    Ok(Some(json!({
        "action_id": body.action_id,
        "decision": "allow",
        "binding_digest": digest,
        "reason": reason,
        "receipt_event_id": receipt_id,
        "approval_request_id": approval_request_id,
        "one_shot": true,
    })))
}

/// Record (idempotently) the durable pending doorbell for this semantic action
/// and return the live approval-request id. Stale pending/approved rows past
/// their expiry are lazily expired first so an abandoned doorbell can never
/// wedge the action behind an unapprovable row.
#[allow(clippy::too_many_arguments)]
async fn upsert_pending_doorbell(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    actor: &str,
    claims: &RunCapabilityClaims,
    body: &AuthorizeActionBody,
    eligible: &EligibleAction,
    digest: &str,
    semantic_digest: &str,
    reason: &str,
) -> Result<Uuid, (StatusCode, Json<Value>)> {
    let doorbell_error = |context: &'static str| {
        move |error_value: sqlx::Error| {
            error(
                StatusCode::INTERNAL_SERVER_ERROR,
                context,
                error_value.to_string(),
            )
        }
    };
    sqlx::query(
        r#"UPDATE company_approval_requests
           SET status='expired',updated_at=clock_timestamp()
           WHERE company_id=$1 AND action_type='native_action' AND subject_id=$2
             AND status IN ('pending','approved')
             AND expires_at IS NOT NULL AND expires_at<=clock_timestamp()"#,
    )
    .bind(company_id)
    .bind(semantic_digest)
    .execute(&mut **tx)
    .await
    .map_err(doorbell_error("native_action_doorbell_expire_failed"))?;
    let display_targets: Vec<String> = body
        .targets
        .iter()
        .take(16)
        .map(|target| bounded_display(target, 512))
        .collect();
    let effect_class =
        native_action_effect_class(&eligible.kind, &body.tool_name, body.command.as_deref());
    let mut request_payload = json!({
        "schema": DOORBELL_SCHEMA,
        "company_id": company_id,
        "run_id": claims.run_id,
        "task_id": claims.task_id,
        "grant_id": claims.grant_id,
        "principal": actor,
        "semantic_digest": semantic_digest,
        "first_action_id": body.action_id,
        "binding_digest": digest,
        "kind": eligible.kind,
        "action_kind": eligible.action_kind,
        "tool_name": body.tool_name.trim(),
        "targets": display_targets,
        "targets_total": body.targets.len(),
        "command": body.command.as_deref().map(|command| bounded_display(command, 2_048)),
        "egress_domain": body.egress_domain.as_deref().map(str::trim),
        "risk_score": eligible.effective_risk,
        "risk_band": risk_band(eligible.effective_risk),
        "effect_class": effect_class,
        "ask_reason": reason,
    });
    if let Some(required_authority) =
        super::agent_oversight::required_authority_for_effect_class(&effect_class)
    {
        request_payload[super::agent_oversight::REQUIRED_AUTHORITY_KEY] = json!(required_authority);
    }
    // The person deciding sees whether the run has read untrusted content.
    // Derived from the server ledger only, never from the caller.
    let sources = super::run_untrusted_ingest::untrusted_sources_tx(tx, company_id, claims.run_id)
        .await
        .map_err(doorbell_error("native_action_doorbell_taint_lookup_failed"))?;
    if !sources.is_empty() {
        let untrusted_sources = super::run_untrusted_ingest::sources_payload(&sources);
        request_payload["untrusted_input"] = json!(true);
        request_payload["untrusted_sources"] = untrusted_sources.clone();
        sqlx::query(
            r#"UPDATE company_approval_requests
               SET request_payload=request_payload
                     || jsonb_build_object('untrusted_input',true,'untrusted_sources',$3::jsonb),
                   updated_at=clock_timestamp()
               WHERE company_id=$1 AND action_type='native_action' AND subject_id=$2
                 AND status='pending'
                 AND request_payload->'untrusted_sources' IS DISTINCT FROM $3::jsonb"#,
        )
        .bind(company_id)
        .bind(semantic_digest)
        .bind(SqlxJson(untrusted_sources))
        .execute(&mut **tx)
        .await
        .map_err(doorbell_error("native_action_doorbell_taint_update_failed"))?;
    }
    sqlx::query(
        r#"INSERT INTO company_approval_requests
             (company_id,risk_domain,risk_level,action_type,subject_type,subject_id,
              request_payload,policy_reason,status,requested_by,expires_at)
           VALUES($1,'agent_native_actions',$2,'native_action','run_capability_action',$3,
                  $4,$5,'pending',$6,clock_timestamp()+($7::bigint*interval '1 second'))
           ON CONFLICT (company_id,subject_id)
             WHERE action_type='native_action' AND status IN ('pending','approved')
             DO NOTHING"#,
    )
    .bind(company_id)
    .bind(risk_band(eligible.effective_risk))
    .bind(semantic_digest)
    .bind(SqlxJson(request_payload))
    .bind(reason)
    .bind(actor)
    .bind(DOORBELL_PENDING_TTL_SECONDS)
    .execute(&mut **tx)
    .await
    .map_err(doorbell_error("native_action_doorbell_insert_failed"))?;
    sqlx::query_scalar(
        r#"SELECT id FROM company_approval_requests
           WHERE company_id=$1 AND action_type='native_action' AND subject_id=$2
             AND status IN ('pending','approved')"#,
    )
    .bind(company_id)
    .bind(semantic_digest)
    .fetch_one(&mut **tx)
    .await
    .map_err(doorbell_error("native_action_doorbell_load_failed"))
}

/// Transaction core of the operator decision on a native-action doorbell.
/// Enforces exact-digest echo, pending status, expiry, and separation of
/// duties before minting (or refusing) the one-shot grant.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn decide_native_action_approval_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    approval_id: Uuid,
    actor: &str,
    decision: &str,
    semantic_digest: &str,
    reason: Option<&str>,
    governance: Value,
) -> Result<Value, (StatusCode, Json<Value>)> {
    let row = sqlx::query(
        r#"SELECT subject_id,status,requested_by,request_payload,
                  (expires_at IS NOT NULL AND expires_at<=clock_timestamp()) AS lapsed
           FROM company_approval_requests
           WHERE company_id=$1 AND id=$2 AND action_type='native_action'
           FOR UPDATE"#,
    )
    .bind(company_id)
    .bind(approval_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error_value| {
        error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "native_action_approval_lookup_failed",
            error_value.to_string(),
        )
    })?;
    let Some(row) = row else {
        return Err(error(
            StatusCode::NOT_FOUND,
            "native_action_approval_not_found",
            "approval request not found",
        ));
    };
    let subject_id: String = row.get("subject_id");
    if subject_id != semantic_digest {
        return Err(error(
            StatusCode::CONFLICT,
            "native_action_approval_binding_invalid",
            "decision is not bound to the exact pending native action",
        ));
    }
    let status: String = row.get("status");
    if status != "pending" {
        return Err(error(
            StatusCode::CONFLICT,
            "native_action_approval_not_pending",
            format!("approval request is already {status}"),
        ));
    }
    if row.get::<bool, _>("lapsed") {
        sqlx::query(
            r#"UPDATE company_approval_requests
               SET status='expired',updated_at=clock_timestamp()
               WHERE company_id=$1 AND id=$2"#,
        )
        .bind(company_id)
        .bind(approval_id)
        .execute(&mut **tx)
        .await
        .map_err(|error_value| {
            error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "native_action_approval_expire_failed",
                error_value.to_string(),
            )
        })?;
        return Err(error(
            StatusCode::CONFLICT,
            "native_action_approval_expired",
            "approval request expired before a decision",
        ));
    }
    let requested_by: Option<String> = row.get("requested_by");
    if requested_by
        .as_deref()
        .is_some_and(|requester| requester.trim().eq_ignore_ascii_case(actor.trim()))
    {
        return Err(error(
            StatusCode::FORBIDDEN,
            "native_action_approval_separation_required",
            "the requesting principal cannot decide its own approval",
        ));
    }
    let Some(human_authority) = super::tool_call_approvals::active_human_decider_authority_tx(
        tx,
        company_id,
        actor,
        &governance,
    )
    .await
    .map_err(|error_value| {
        error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "native_action_approval_decider_lookup_failed",
            error_value.to_string(),
        )
    })?
    else {
        return Err(super::tool_call_approvals::human_membership_required());
    };
    let request_payload: SqlxJson<Value> = row.get("request_payload");
    let effect_class = request_payload
        .0
        .get("effect_class")
        .and_then(Value::as_str)
        .unwrap_or("unclassified_mutation");
    let derived_authority =
        super::agent_oversight::required_authority_for_effect_class(effect_class);
    let declared_authority = request_payload
        .0
        .get(super::agent_oversight::REQUIRED_AUTHORITY_KEY)
        .and_then(Value::as_str);
    if declared_authority
        .is_some_and(|declared| !super::agent_oversight::is_known_required_authority(declared))
        || derived_authority.is_some_and(|required| {
            declared_authority.is_some_and(|declared| !declared.eq_ignore_ascii_case(required))
        })
    {
        return Err(error(
            StatusCode::FORBIDDEN,
            "approval_effect_authority_mismatch",
            "approval authority does not match its effect class",
        ));
    }
    let mut effective_payload = request_payload.0.clone();
    if let Some(required) = derived_authority {
        effective_payload[super::agent_oversight::REQUIRED_AUTHORITY_KEY] = json!(required);
    }
    if let Some(refusal) = super::tool_call_approvals::declared_authority_refusal(
        &human_authority.role,
        &effective_payload,
    ) {
        return Err(refusal);
    }
    let (status_value, event_action, severity, grant_ttl) = match decision {
        "approve" => (
            "approved",
            "native_action_grant_issued",
            "info",
            Some(DOORBELL_GRANT_TTL_SECONDS),
        ),
        "reject" => ("rejected", "native_action_grant_rejected", "warning", None),
        _ => {
            return Err(error(
                StatusCode::BAD_REQUEST,
                "native_action_approval_decision_invalid",
                "decision must be approve or reject",
            ));
        }
    };
    let mut authority_metadata = json!({"effect_class":effect_class});
    if let Some(required) = derived_authority {
        authority_metadata[super::agent_oversight::REQUIRED_AUTHORITY_KEY] = json!(required);
    }
    sqlx::query(
        r#"UPDATE company_approval_requests
           SET status=$3,decided_by=$4,decided_at=clock_timestamp(),
               expires_at=CASE WHEN $5::bigint IS NULL THEN expires_at
                               ELSE clock_timestamp()+($5::bigint*interval '1 second') END,
               request_payload=request_payload || $6::jsonb,
               updated_at=clock_timestamp()
           WHERE company_id=$1 AND id=$2"#,
    )
    .bind(company_id)
    .bind(approval_id)
    .bind(status_value)
    .bind(actor)
    .bind(grant_ttl)
    .bind(SqlxJson(authority_metadata))
    .execute(&mut **tx)
    .await
    .map_err(|error_value| {
        error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "native_action_approval_decide_failed",
            error_value.to_string(),
        )
    })?;
    let receipt_subject = request_payload
        .0
        .get("first_action_id")
        .and_then(Value::as_str)
        .and_then(|value| Uuid::parse_str(value).ok())
        .unwrap_or(approval_id);
    let receipt_id = insert_run_capability_action_receipt(
        tx,
        company_id,
        actor,
        event_action,
        receipt_subject,
        json!({
            "schema": DOORBELL_DECISION_SCHEMA,
            "approval_request_id": approval_id,
            "semantic_digest": semantic_digest,
            "binding_digest": request_payload.0.get("binding_digest"),
            "decision": status_value,
            "decided_by": actor,
            "requested_by": requested_by,
            "effect_class": effect_class,
            "required_authority": derived_authority,
            "human_authority": {
                "principal_token_id": human_authority.token_id,
                "membership_id": human_authority.membership_id,
                "human_identity_id": human_authority.human_identity_id,
                "role": human_authority.role,
            },
            "reason": reason,
            "one_shot": true,
            "grant_ttl_seconds": grant_ttl,
            "governance": governance,
        }),
        severity,
    )
    .await?;
    Ok(json!({
        "schema": DOORBELL_DECISION_SCHEMA,
        "approval_request_id": approval_id,
        "status": status_value,
        "decided_by": actor,
        "receipt_event_id": receipt_id,
        "semantic_digest": semantic_digest,
        "one_shot": true,
        "grant_expires_in_seconds": grant_ttl,
    }))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct DoorbellDecisionBody {
    schema: String,
    decision: String,
    semantic_digest: String,
    #[serde(default)]
    reason: Option<String>,
}

async fn decide_native_action_approval(
    State(state): State<ConsoleState>,
    Path((company_id, approval_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<DoorbellDecisionBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    if body.schema != DOORBELL_DECISION_SCHEMA {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "native_action_approval_schema_invalid",
            "unsupported approval decision schema",
        ));
    }
    if body
        .reason
        .as_deref()
        .is_some_and(|reason| reason.len() > 1_024 || reason.chars().any(char::is_control))
    {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "native_action_approval_reason_invalid",
            "reason must contain at most 1024 safe characters",
        ));
    }
    admission.require_company(company_id)?;
    let pool = state.company_db.as_ref().ok_or_else(super::no_db)?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error_value| {
            error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "native_action_approval_transaction_failed",
                error_value.to_string(),
            )
        })?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::http_api::HUMAN_APPROVAL_SCOPE,
    )
    .await?;
    let revalidated = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::http_api::HUMAN_APPROVAL_SCOPE,
    )
    .await;
    let (actor, governance) = match revalidated {
        Ok(value) => value,
        Err(refusal) => {
            if super::agent_oversight::is_reserved_authority_refusal(&refusal) {
                let refusal_actor = admission.actor.clone();
                drop(tx);
                super::http_worker::record_governance_refusal(
                    &state,
                    company_id,
                    &refusal_actor,
                    "native_action_approval_decision_refused",
                    "native_action_approval",
                    approval_id.to_string(),
                    refusal.0,
                    &refusal.1 .0,
                )
                .await;
            }
            return Err(refusal);
        }
    };
    let receipt = match decide_native_action_approval_tx(
        &mut tx,
        company_id,
        approval_id,
        &actor,
        &body.decision,
        &body.semantic_digest,
        body.reason.as_deref(),
        governance,
    )
    .await
    {
        Ok(receipt) => receipt,
        Err(refusal) => {
            if super::agent_oversight::is_reserved_authority_refusal(&refusal) {
                drop(tx);
                super::http_worker::record_governance_refusal(
                    &state,
                    company_id,
                    &actor,
                    "native_action_approval_decision_refused",
                    "native_action_approval",
                    approval_id.to_string(),
                    refusal.0,
                    &refusal.1 .0,
                )
                .await;
            }
            return Err(refusal);
        }
    };
    tx.commit().await.map_err(|error_value| {
        error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "native_action_approval_commit_failed",
            error_value.to_string(),
        )
    })?;
    Ok(Json(receipt))
}

fn issuance_matches_claims(issuance: &Value, claims: &RunCapabilityClaims) -> bool {
    let mut expected = json!({
        "grant_id": claims.grant_id,
        "company_id": claims.company_id,
        "run_id": claims.run_id,
        "task_id": claims.task_id,
        "principal": claims.principal,
        "role": claims.role,
        "provider": claims.provider,
        "model": claims.model,
        "scopes": claims.scopes,
        "policy_version": claims.policy_version,
        "mcp_tools": claims.mcp_tools,
        "workspace_roots": claims.workspace_roots,
        "command_prefixes": claims.command_prefixes,
        "egress_domains": claims.egress_domains,
        "native_tools": claims.native_tools,
        "allow_subagents": claims.allow_subagents,
        "risk_ceiling": claims.risk_ceiling,
        "issued_at_unix": claims.issued_at_unix,
        "expires_at_unix": claims.expires_at_unix,
        "delegable": claims.delegable,
    });
    // The signer omits these when unset, and issuance receipts spell "unset"
    // either as an absent key or as null. Unset must stay unset, and a set
    // budget ceiling or guardrail digest must match the receipt exactly.
    let optional_claims_match = [
        (
            "budget_monthly_cents",
            claims.budget_monthly_cents.map(|value| json!(value)),
        ),
        (
            "guardrail_contract_digest",
            claims
                .guardrail_contract_digest
                .as_ref()
                .map(|value| json!(value)),
        ),
    ]
    .into_iter()
    .all(|(key, value)| issuance.get(key).filter(|recorded| !recorded.is_null()) == value.as_ref());
    if !optional_claims_match {
        return false;
    }
    if let Some(expected) = expected.as_object_mut() {
        for (key, value) in [
            (
                "parent_run_id",
                claims.parent_run_id.map(|value| json!(value)),
            ),
            ("root_run_id", claims.root_run_id.map(|value| json!(value))),
            ("spawn_id", claims.spawn_id.map(|value| json!(value))),
            (
                "subagent_role",
                claims.subagent_role.as_ref().map(|value| json!(value)),
            ),
        ] {
            if let Some(value) = value {
                expected.insert(key.to_owned(), value);
            }
        }
    }
    expected.as_object().is_some_and(|expected| {
        expected
            .iter()
            .all(|(key, value)| issuance.get(key) == Some(value))
    })
}

async fn insert_run_capability_action_receipt(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    actor: &str,
    action: &str,
    action_id: Uuid,
    mut payload: Value,
    severity: &str,
) -> Result<Uuid, (StatusCode, Json<Value>)> {
    let receipt_sequence: i64 = sqlx::query_scalar(
        r#"SELECT count(*) + 1
           FROM governance_events
           WHERE company_id=$1 AND subject_type=$2 AND subject_id=$3"#,
    )
    .bind(company_id)
    .bind(RECEIPT_SUBJECT)
    .bind(action_id.to_string())
    .fetch_one(&mut **tx)
    .await
    .map_err(|error_value| {
        error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "run_capability_receipt_sequence_failed",
            error_value.to_string(),
        )
    })?;
    payload["receipt_sequence"] = json!(receipt_sequence);
    sqlx::query_scalar(
        r#"INSERT INTO governance_events
             (company_id,actor,action,subject_type,subject_id,payload,severity,origin)
           VALUES($1,$2,$3,$4,$5,$6,$7,'system') RETURNING id"#,
    )
    .bind(company_id)
    .bind(actor)
    .bind(action)
    .bind(RECEIPT_SUBJECT)
    .bind(action_id.to_string())
    .bind(SqlxJson(payload))
    .bind(severity)
    .fetch_one(&mut **tx)
    .await
    .map_err(|error_value| {
        error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "run_capability_receipt_failed",
            error_value.to_string(),
        )
    })
}

pub(crate) async fn validate_live_grant_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    run_id: Uuid,
    payload: &str,
    signature: &str,
    require_unexpired: bool,
) -> Result<RunCapabilityClaims, (StatusCode, Json<Value>)> {
    let claims = if require_unexpired {
        verify_encoded_run_capability_grant_from_environment(payload, signature, now_unix()?)
    } else {
        verify_encoded_run_capability_grant_signature_from_environment(payload, signature)
    }
    .map_err(|message| error(StatusCode::UNAUTHORIZED, "run_capability_invalid", message))?;
    if claims.company_id != company_id || claims.run_id != run_id || claims.delegable {
        return Err(error(
            StatusCode::FORBIDDEN,
            "run_capability_identity_mismatch",
            "signed grant contradicts the authenticated tenant or run",
        ));
    }
    let run =
        sqlx::query("SELECT status,meta FROM agent_runs WHERE company_id=$1 AND id=$2 FOR UPDATE")
            .bind(company_id)
            .bind(run_id)
            .fetch_optional(&mut **tx)
            .await
            .map_err(|error_value| {
                error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "run_capability_run_lookup_failed",
                    error_value.to_string(),
                )
            })?
            .ok_or_else(|| {
                error(
                    StatusCode::NOT_FOUND,
                    "run_capability_run_not_found",
                    "governed run was not found in this tenant",
                )
            })?;
    let status: String = run.get("status");
    let meta: SqlxJson<Value> = run.get("meta");
    if status != "running"
        || meta.0.get("provider").and_then(Value::as_str) != Some(claims.provider.as_str())
        || meta.0.get("model").and_then(Value::as_str) != Some(claims.model.as_str())
    {
        return Err(error(
            StatusCode::CONFLICT,
            "run_capability_run_inactive",
            "run is not active or its immutable provider/model binding changed",
        ));
    }
    let issuance = sqlx::query_scalar::<_, SqlxJson<Value>>(
        r#"SELECT payload FROM governance_events
           WHERE company_id=$1 AND action='run_capability_grant_issued'
             AND subject_type='agent_run' AND subject_id=$2
             AND payload->>'grant_id'=$3
           ORDER BY created_at DESC,id DESC LIMIT 1"#,
    )
    .bind(company_id)
    .bind(run_id.to_string())
    .bind(claims.grant_id.to_string())
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error_value| {
        error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "run_capability_issuance_lookup_failed",
            error_value.to_string(),
        )
    })?;
    let Some(issuance) = issuance else {
        return Err(error(
            StatusCode::UNAUTHORIZED,
            "run_capability_not_issued",
            "signed grant has no matching server issuance receipt",
        ));
    };
    if !issuance_matches_claims(&issuance.0, &claims) {
        return Err(error(
            StatusCode::UNAUTHORIZED,
            "run_capability_issuance_mismatch",
            "signed grant claims do not match the immutable issuance receipt",
        ));
    }
    let principal_is_active: bool = sqlx::query_scalar(
        r#"SELECT EXISTS(
             SELECT 1 FROM company_agents
             WHERE company_id=$1 AND name=$2 AND status='active' AND lower(role)=lower($3)
           )"#,
    )
    .bind(company_id)
    .bind(&claims.principal)
    .bind(&claims.role)
    .fetch_one(&mut **tx)
    .await
    .map_err(|error_value| {
        error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "run_capability_principal_lookup_failed",
            error_value.to_string(),
        )
    })?;
    if !principal_is_active {
        return Err(error(
            StatusCode::UNAUTHORIZED,
            "run_capability_principal_inactive",
            "run capability principal is no longer active in the admitted tenant role",
        ));
    }
    Ok(claims)
}

async fn authorize_action(
    State(state): State<ConsoleState>,
    Path((company_id, run_id)): Path<(Uuid, Uuid)>,
    Json(body): Json<AuthorizeActionBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    if body.schema != ACTION_SCHEMA {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "run_capability_action_schema_invalid",
            "unsupported native action schema",
        ));
    }
    let pool = state.company_db.as_ref().ok_or_else(super::no_db)?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error_value| {
            error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "run_capability_transaction_failed",
                error_value.to_string(),
            )
        })?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1::text, 492846983221))")
        .bind(body.action_id)
        .execute(&mut *tx)
        .await
        .map_err(|error_value| {
            error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "run_capability_action_lock_failed",
                error_value.to_string(),
            )
        })?;
    let claims = validate_live_grant_tx(
        &mut tx,
        company_id,
        run_id,
        &body.grant_payload,
        &body.grant_signature,
        true,
    )
    .await?;
    let actor = claims.principal.clone();
    // This route skips principal-token admission, and a signed grant outlives
    // the run's admission, so the principal's oversight is re-read here.
    // Settlement stays open: it records the outcome of an action already
    // authorized, and refusing it would lose that evidence.
    if let Some(suspension) =
        super::agent_oversight::principal_suspension_tx(&mut tx, company_id, &actor)
            .await
            .map_err(|error_value| {
                error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "run_capability_oversight_lookup_failed",
                    error_value.to_string(),
                )
            })?
    {
        let refusal = suspension.refusal();
        drop(tx);
        super::http_worker::record_governance_refusal(
            &state,
            company_id,
            &actor,
            "run_capability_action_refused",
            "agent_run",
            run_id.to_string(),
            refusal.0,
            &refusal.1 .0,
        )
        .await;
        return Err(refusal);
    }
    // The signed run grant authenticates the provider child process, never a
    // person, so an `approval` carried on this route is the run deciding its
    // own request. People decide on the native-action doorbell route; the run
    // then consumes that one-shot decision by retrying the identical action.
    if let Some(approval) = body.approval.as_ref() {
        let mut refusal = super::agent_oversight::decider_not_human();
        refusal.1 .0["attempted_approval"] = json!({
            "action_id": body.action_id,
            "decision": bounded_display(&approval.decision, 64),
            "binding_digest": bounded_display(&approval.binding_digest, 128),
            "option_id": approval
                .option_id
                .as_deref()
                .map(|option_id| bounded_display(option_id, 256)),
            "decide_route": "/api/company/companies/:company_id/native-action-approvals/:approval_id/decision",
        });
        drop(tx);
        super::http_worker::record_governance_refusal(
            &state,
            company_id,
            &actor,
            "run_capability_action_refused",
            "agent_run",
            run_id.to_string(),
            refusal.0,
            &refusal.1 .0,
        )
        .await;
        return Err(refusal);
    }
    let eligible = match eligible_action(&claims, &body) {
        Ok(eligible) => eligible,
        Err(reason) => {
            let fallback = EligibleAction {
                kind: body.kind.trim().to_ascii_lowercase(),
                action_kind: "tool_execution",
                effective_risk: body.risk_score.clamp(0.0, 1.0),
                baseline: BaselineDecision::Ask,
            };
            let digest = action_digest(company_id, run_id, &claims, &body, &fallback);
            // The denied action's own receipt is immutable: a retry that reuses
            // the same action_id (e.g. after a client-side timeout) must replay
            // the original decision instead of minting a fresh audit row.
            let existing_denial = sqlx::query(
                r#"SELECT id,payload
                   FROM governance_events
                   WHERE company_id=$1 AND subject_type=$2 AND subject_id=$3
                     AND action='run_capability_action_denied'
                   ORDER BY created_at,id LIMIT 1"#,
            )
            .bind(company_id)
            .bind(RECEIPT_SUBJECT)
            .bind(body.action_id.to_string())
            .fetch_optional(&mut *tx)
            .await
            .map_err(|error_value| {
                error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "run_capability_receipt_lookup_failed",
                    error_value.to_string(),
                )
            })?;
            if let Some(row) = existing_denial {
                let existing_payload: SqlxJson<Value> = row.get("payload");
                if existing_payload
                    .0
                    .get("binding_digest")
                    .and_then(Value::as_str)
                    != Some(digest.as_str())
                {
                    return Err(error(
                        StatusCode::CONFLICT,
                        "run_capability_action_replay_conflict",
                        "action id was already bound to a different native action",
                    ));
                }
                tx.commit().await.map_err(|error_value| {
                    error(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "run_capability_commit_failed",
                        error_value.to_string(),
                    )
                })?;
                let receipt_id: Uuid = row.get("id");
                let existing_reason = existing_payload
                    .0
                    .get("reason")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .unwrap_or_else(|| reason.clone());
                let mut response = json!({
                    "action_id": body.action_id,
                    "decision": "deny",
                    "binding_digest": digest,
                    "reason": existing_reason,
                    "receipt_event_id": receipt_id,
                    "idempotent": true,
                });
                if let Some(approval_request_id) = existing_payload
                    .0
                    .get("approval_request_id")
                    .and_then(Value::as_str)
                {
                    response["approval_request_id"] = json!(approval_request_id);
                    response["approval"] = json!({
                        "decide_path": format!(
                            "/api/company/companies/{company_id}/native-action-approvals/{approval_request_id}/decision"
                        ),
                        "retry": "after a separate human approves this exact denied action, re-run the same tool call once",
                    });
                }
                return Ok((StatusCode::OK, Json(response)));
            }
            // Ceiling denials of the bounded action kinds arm the one-shot
            // doorbell: a separate human can approve this exact action once,
            // and the identical retry (a fresh action_id) consumes the grant.
            // The denied action's own receipts stay immutable either way.
            let doorbell_kind = matches!(
                fallback.kind.as_str(),
                "file_read" | "file_write" | "shell" | "browser" | "mcp"
            );
            let semantic_digest = semantic_action_digest(company_id, run_id, &body);
            if doorbell_kind {
                if let Some(allowed) = consume_one_shot_grant(
                    &mut tx,
                    company_id,
                    &actor,
                    &claims,
                    &body,
                    &fallback,
                    &digest,
                    &semantic_digest,
                )
                .await?
                {
                    tx.commit().await.map_err(|error_value| {
                        error(
                            StatusCode::INTERNAL_SERVER_ERROR,
                            "run_capability_commit_failed",
                            error_value.to_string(),
                        )
                    })?;
                    return Ok((StatusCode::OK, Json(allowed)));
                }
            }
            let approval_request_id = if doorbell_kind {
                Some(
                    upsert_pending_doorbell(
                        &mut tx,
                        company_id,
                        &actor,
                        &claims,
                        &body,
                        &fallback,
                        &digest,
                        &semantic_digest,
                        &reason,
                    )
                    .await?,
                )
            } else {
                None
            };
            let mut payload = receipt_payload(&claims, &body, &fallback, &digest, "deny", &reason);
            if let Some(approval_request_id) = approval_request_id {
                payload["approval_request_id"] = json!(approval_request_id);
                payload["semantic_digest"] = json!(semantic_digest);
            }
            let receipt_id = insert_run_capability_action_receipt(
                &mut tx,
                company_id,
                &actor,
                "run_capability_action_denied",
                body.action_id,
                payload,
                "warning",
            )
            .await?;
            tx.commit().await.map_err(|error_value| {
                error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "run_capability_commit_failed",
                    error_value.to_string(),
                )
            })?;
            let mut response = json!({
                "action_id": body.action_id,
                "decision": "deny",
                "binding_digest": digest,
                "reason": reason,
                "receipt_event_id": receipt_id,
            });
            if let Some(approval_request_id) = approval_request_id {
                response["approval_request_id"] = json!(approval_request_id);
                response["approval"] = json!({
                    "decide_path": format!(
                        "/api/company/companies/{company_id}/native-action-approvals/{approval_request_id}/decision"
                    ),
                    "retry": "after a separate human approves this exact denied action, re-run the same tool call once",
                });
            }
            return Ok((StatusCode::OK, Json(response)));
        }
    };
    let digest = action_digest(company_id, run_id, &claims, &body, &eligible);

    let existing = sqlx::query(
        r#"SELECT action,payload
           FROM governance_events
           WHERE company_id=$1 AND subject_type=$2 AND subject_id=$3
             AND action IN (
               'run_capability_action_authorization_requested',
               'run_capability_action_allowed',
               'run_capability_action_denied'
             )
           ORDER BY created_at,id"#,
    )
    .bind(company_id)
    .bind(RECEIPT_SUBJECT)
    .bind(body.action_id.to_string())
    .fetch_all(&mut *tx)
    .await
    .map_err(|error_value| {
        error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "run_capability_receipt_lookup_failed",
            error_value.to_string(),
        )
    })?;
    for row in &existing {
        let payload: SqlxJson<Value> = row.get("payload");
        if payload.0.get("binding_digest").and_then(Value::as_str) != Some(digest.as_str()) {
            return Err(error(
                StatusCode::CONFLICT,
                "run_capability_action_replay_conflict",
                "action id was already bound to a different native action",
            ));
        }
        let action: String = row.get("action");
        if matches!(
            action.as_str(),
            "run_capability_action_allowed" | "run_capability_action_denied"
        ) {
            let decision = if action.ends_with("allowed") {
                "allow"
            } else {
                "deny"
            };
            tx.commit().await.map_err(|error_value| {
                error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "run_capability_commit_failed",
                    error_value.to_string(),
                )
            })?;
            return Ok((
                StatusCode::OK,
                Json(json!({
                    "action_id": body.action_id,
                    "decision": decision,
                    "binding_digest": digest,
                    "reason": "idempotent authorization replay",
                    "idempotent": true,
                })),
            ));
        }
    }

    let (baseline, reason) =
        explicit_preference_decision(&mut tx, company_id, &actor, &claims, &body, &eligible)
            .await?
            .unwrap_or_else(|| {
                let reason = match eligible.baseline {
                    BaselineDecision::Allow => {
                        "role/risk default permits this bounded low-risk action"
                    }
                    BaselineDecision::Ask => "role/risk default requires exact human approval",
                };
                (eligible.baseline, reason.to_owned())
            });
    // A run that has read untrusted content may be acting on instructions
    // inside it, so neither a standing preference nor the role/risk default
    // may auto-allow its mutating actions: they go to the human doorbell.
    let (baseline, reason) = if matches!(baseline, BaselineDecision::Allow)
        && TAINT_GATED_KINDS.contains(&eligible.kind.as_str())
        && super::run_untrusted_ingest::run_is_tainted_tx(&mut tx, company_id, run_id)
            .await
            .map_err(|error_value| {
                error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "run_capability_taint_lookup_failed",
                    error_value.to_string(),
                )
            })? {
        (
            BaselineDecision::Ask,
            format!("{TAINTED_RUN_ASK_REASON} (would otherwise allow: {reason})"),
        )
    } else {
        (baseline, reason)
    };
    if matches!(baseline, BaselineDecision::Ask) {
        let semantic_digest = semantic_action_digest(company_id, run_id, &body);
        if let Some(allowed) = consume_one_shot_grant(
            &mut tx,
            company_id,
            &actor,
            &claims,
            &body,
            &eligible,
            &digest,
            &semantic_digest,
        )
        .await?
        {
            tx.commit().await.map_err(|error_value| {
                error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "run_capability_commit_failed",
                    error_value.to_string(),
                )
            })?;
            return Ok((StatusCode::OK, Json(allowed)));
        }
        let approval_request_id = upsert_pending_doorbell(
            &mut tx,
            company_id,
            &actor,
            &claims,
            &body,
            &eligible,
            &digest,
            &semantic_digest,
            &reason,
        )
        .await?;
        let mut payload = receipt_payload(
            &claims,
            &body,
            &eligible,
            &digest,
            "require_approval",
            &reason,
        );
        payload["approval_request_id"] = json!(approval_request_id);
        payload["semantic_digest"] = json!(semantic_digest);
        let receipt_id = insert_run_capability_action_receipt(
            &mut tx,
            company_id,
            &actor,
            "run_capability_action_authorization_requested",
            body.action_id,
            payload,
            "info",
        )
        .await?;
        tx.commit().await.map_err(|error_value| {
            error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "run_capability_commit_failed",
                error_value.to_string(),
            )
        })?;
        return Ok((
            StatusCode::ACCEPTED,
            Json(json!({
                "action_id": body.action_id,
                "decision": "require_approval",
                "binding_digest": digest,
                "reason": reason,
                "receipt_event_id": receipt_id,
                "approval_request_id": approval_request_id,
                "approval": {
                    "decide_path": format!(
                        "/api/company/companies/{company_id}/native-action-approvals/{approval_request_id}/decision"
                    ),
                    "retry": "after a separate human approves, re-run the exact same tool call once",
                },
            })),
        ));
    }
    let payload = receipt_payload(&claims, &body, &eligible, &digest, "allow", &reason);
    let receipt_id = insert_run_capability_action_receipt(
        &mut tx,
        company_id,
        &actor,
        "run_capability_action_allowed",
        body.action_id,
        payload,
        "info",
    )
    .await?;
    tx.commit().await.map_err(|error_value| {
        error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "run_capability_commit_failed",
            error_value.to_string(),
        )
    })?;
    Ok((
        StatusCode::OK,
        Json(json!({
            "action_id": body.action_id,
            "decision": "allow",
            "binding_digest": digest,
            "reason": reason,
            "receipt_event_id": receipt_id,
        })),
    ))
}

async fn settle_action(
    State(state): State<ConsoleState>,
    Path((company_id, run_id, action_id)): Path<(Uuid, Uuid, Uuid)>,
    Json(body): Json<SettleActionBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    if body.schema != ACTION_SCHEMA
        || !matches!(body.outcome.as_str(), "success" | "error" | "cancelled")
        || !body.binding_digest.starts_with("sha256:")
        || body.binding_digest.len() != 71
        || body
            .result_digest
            .as_deref()
            .is_some_and(|digest| !digest.starts_with("sha256:") || digest.len() != 71)
    {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "run_capability_settlement_invalid",
            "settlement schema, outcome, or digest is invalid",
        ));
    }
    let pool = state.company_db.as_ref().ok_or_else(super::no_db)?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error_value| {
            error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "run_capability_transaction_failed",
                error_value.to_string(),
            )
        })?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1::text, 492846983221))")
        .bind(action_id)
        .execute(&mut *tx)
        .await
        .map_err(|error_value| {
            error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "run_capability_action_lock_failed",
                error_value.to_string(),
            )
        })?;
    let claims = validate_live_grant_tx(
        &mut tx,
        company_id,
        run_id,
        &body.grant_payload,
        &body.grant_signature,
        false,
    )
    .await?;
    let actor = claims.principal.clone();
    let receipts = sqlx::query(
        r#"SELECT id,action,payload
           FROM governance_events
           WHERE company_id=$1 AND subject_type=$2 AND subject_id=$3
             AND action IN ('run_capability_action_allowed','run_capability_action_settled')
           ORDER BY created_at,id"#,
    )
    .bind(company_id)
    .bind(RECEIPT_SUBJECT)
    .bind(action_id.to_string())
    .fetch_all(&mut *tx)
    .await
    .map_err(|error_value| {
        error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "run_capability_receipt_lookup_failed",
            error_value.to_string(),
        )
    })?;
    let mut allowed = false;
    for row in receipts {
        let action: String = row.get("action");
        let payload: SqlxJson<Value> = row.get("payload");
        if payload.0.get("binding_digest").and_then(Value::as_str)
            != Some(body.binding_digest.as_str())
        {
            return Err(error(
                StatusCode::CONFLICT,
                "run_capability_settlement_binding_invalid",
                "settlement does not match the authorized native action",
            ));
        }
        if action == "run_capability_action_allowed" {
            allowed = true;
        } else if action == "run_capability_action_settled" {
            if payload.0.get("outcome").and_then(Value::as_str) != Some(body.outcome.as_str())
                || payload.0.get("result_digest").and_then(Value::as_str)
                    != body.result_digest.as_deref()
            {
                return Err(error(
                    StatusCode::CONFLICT,
                    "run_capability_settlement_replay_conflict",
                    "action was already settled with a different terminal result",
                ));
            }
            tx.commit().await.map_err(|error_value| {
                error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "run_capability_commit_failed",
                    error_value.to_string(),
                )
            })?;
            // An idempotent replay confirms against the SAME immutable
            // receipt the first settlement wrote — callers (the governance
            // hook) require the receipt identity to accept the confirmation.
            let receipt_event_id: Uuid = row.get("id");
            return Ok(Json(json!({
                "action_id": action_id,
                "settled": true,
                "idempotent": true,
                "receipt_event_id": receipt_event_id,
            })));
        }
    }
    if !allowed {
        return Err(error(
            StatusCode::CONFLICT,
            "run_capability_action_not_authorized",
            "native action has no matching allow receipt",
        ));
    }
    let payload = json!({
        "schema": "hsm.company_os.run_capability_action_settlement.v1",
        "grant_id": claims.grant_id,
        "run_id": run_id,
        "action_id": action_id,
        "binding_digest": body.binding_digest,
        "outcome": body.outcome,
        "result_digest": body.result_digest,
    });
    let receipt_id = insert_run_capability_action_receipt(
        &mut tx,
        company_id,
        &actor,
        "run_capability_action_settled",
        action_id,
        payload,
        if body.outcome == "success" {
            "info"
        } else {
            "warning"
        },
    )
    .await?;
    tx.commit().await.map_err(|error_value| {
        error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "run_capability_commit_failed",
            error_value.to_string(),
        )
    })?;
    Ok(Json(json!({
        "action_id": action_id,
        "settled": true,
        "outcome": body.outcome,
        "receipt_event_id": receipt_id,
    })))
}

async fn action_status(
    State(state): State<ConsoleState>,
    Path((company_id, run_id, action_id)): Path<(Uuid, Uuid, Uuid)>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let payload = headers
        .get(RUN_CAPABILITY_GRANT_HEADER)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty() && value.len() <= 65_536)
        .ok_or_else(|| {
            error(
                StatusCode::UNAUTHORIZED,
                "run_capability_status_grant_missing",
                "signed run grant is required for native action status",
            )
        })?;
    let signature = headers
        .get(RUN_CAPABILITY_SIGNATURE_HEADER)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty() && value.len() <= 256)
        .ok_or_else(|| {
            error(
                StatusCode::UNAUTHORIZED,
                "run_capability_status_signature_missing",
                "signed run grant signature is required for native action status",
            )
        })?;
    let claims = verify_encoded_run_capability_grant_signature_from_environment(payload, signature)
        .map_err(|message| {
            error(
                StatusCode::UNAUTHORIZED,
                "run_capability_status_invalid",
                message,
            )
        })?;
    if claims.company_id != company_id || claims.run_id != run_id || claims.delegable {
        return Err(error(
            StatusCode::FORBIDDEN,
            "run_capability_status_identity_mismatch",
            "signed grant contradicts the requested tenant or run",
        ));
    }
    let pool = state.company_db.as_ref().ok_or_else(super::no_db)?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error_value| {
            error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "run_capability_status_transaction_failed",
                error_value.to_string(),
            )
        })?;
    let receipt = sqlx::query(
        r#"SELECT id,payload
           FROM governance_events
           WHERE company_id=$1 AND subject_type=$2 AND subject_id=$3
             AND action='run_capability_action_denied'
             AND payload->>'grant_id'=$4 AND payload->>'run_id'=$5
           ORDER BY created_at DESC,id DESC LIMIT 1"#,
    )
    .bind(company_id)
    .bind(RECEIPT_SUBJECT)
    .bind(action_id.to_string())
    .bind(claims.grant_id.to_string())
    .bind(run_id.to_string())
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error_value| {
        error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "run_capability_status_lookup_failed",
            error_value.to_string(),
        )
    })?;
    tx.rollback().await.map_err(|error_value| {
        error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "run_capability_status_transaction_failed",
            error_value.to_string(),
        )
    })?;
    let Some(receipt) = receipt else {
        return Err(error(
            StatusCode::NOT_FOUND,
            "run_capability_denial_not_found",
            "no exact native action denial receipt exists",
        ));
    };
    let receipt_event_id: Uuid = receipt.get("id");
    let payload: SqlxJson<Value> = receipt.get("payload");
    let payload = payload.0;
    let binding_digest = payload
        .get("binding_digest")
        .and_then(Value::as_str)
        .filter(|digest| digest.starts_with("sha256:") && digest.len() == 71)
        .ok_or_else(|| {
            error(
                StatusCode::CONFLICT,
                "run_capability_denial_receipt_invalid",
                "denial receipt lacks its exact action binding",
            )
        })?;
    Ok(Json(json!({
        "schema": "hsm.company_os.native_action_status.v1",
        "company_id": company_id,
        "run_id": run_id,
        "action_id": action_id,
        "decision": "deny",
        "binding_digest": binding_digest,
        "receipt_event_id": receipt_event_id,
        "kind": payload.get("kind").cloned().unwrap_or(Value::Null),
        "tool_name": payload.get("tool_name").cloned().unwrap_or(Value::Null),
        "command_digest": payload.get("command_digest").cloned().unwrap_or(Value::Null),
        // A denial that opened a doorbell keeps its linkage on read-back: a
        // caller polling status after the fact must see the same
        // approval_request_id the synchronous refusal carried.
        "approval_request_id": payload.get("approval_request_id").cloned().unwrap_or(Value::Null),
    })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        body::{to_bytes, Body},
        http::{Method, Request},
    };
    use tower::ServiceExt;

    const TEST_SIGNING_KEY: [u8; 32] = *b"0123456789abcdef0123456789abcdef";
    const TEST_SIGNING_KEY_ENV: &str = "base64:MDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWY=";

    struct GovernedActionFixture {
        company_id: Uuid,
        run_id: Uuid,
        signed: company_os_run_capability::SignedGrant,
        state: ConsoleState,
    }

    async fn seed_governed_action_fixture(
        pool: &sqlx::PgPool,
        slug: &str,
        actor: &str,
        issued_at_unix: i64,
        expires_at_unix: i64,
        workspace_root: &str,
        issuance: bool,
    ) -> GovernedActionFixture {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id",
        )
        .bind(slug)
        .fetch_one(pool)
        .await
        .unwrap();
        let run_id = Uuid::new_v4();
        sqlx::query(
            r#"INSERT INTO agent_runs(id,company_id,status,external_system,meta)
               VALUES($1,$2,'running','zeron-desktop',$3)"#,
        )
        .bind(run_id)
        .bind(company_id)
        .bind(SqlxJson(json!({
            "provider": "omp",
            "model": "openrouter/stealth/ox-alpha",
        })))
        .execute(pool)
        .await
        .unwrap();
        let principal_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,$2,'owner','active') RETURNING id",
        )
        .bind(company_id)
        .bind(actor)
        .fetch_one(pool)
        .await
        .unwrap();
        let raw_token = format!("hsmp_{slug}_{actor}");
        sqlx::query(
            r#"INSERT INTO company_principal_tokens
               (company_id,principal,token_hash,created_by,principal_kind,principal_id)
               VALUES($1,$2,$3,'test','company_agent',$4)"#,
        )
        .bind(company_id)
        .bind(actor)
        .bind(super::super::work_package_governance::hash_principal_token(
            &raw_token,
        ))
        .bind(principal_id)
        .execute(pool)
        .await
        .unwrap();
        let grantor_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'grant-root','owner','active') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap();
        sqlx::query(
            r#"INSERT INTO company_delegations
               (company_id,grantor,grantee,action_scope,expires_at,
                grantor_kind,grantor_id,grantee_kind,grantee_id)
               VALUES($1,'grant-root',$2,$3,now()+interval '1 hour',
                      'company_agent',$4,'company_agent',$5)"#,
        )
        .bind(company_id)
        .bind(actor)
        .bind(super::super::work_package_governance::SCOPE_TASKS)
        .bind(grantor_id)
        .bind(principal_id)
        .execute(pool)
        .await
        .unwrap();
        let signed = company_os_run_capability::issue(
            &TEST_SIGNING_KEY,
            company_os_run_capability::GrantRequest {
                company_id,
                run_id,
                task_id: None,
                principal: actor.into(),
                role: "owner".into(),
                provider: "omp".into(),
                model: "openrouter/stealth/ox-alpha".into(),
                workspace_roots: vec![workspace_root.into()],
                policy_version: Some("policy-v1".into()),
                guardrail_contract_digest: None,
                allow_subagents: false,
                budget_monthly_cents: None,
                issued_at_unix,
                expires_at_unix,
            },
        )
        .unwrap();
        if issuance {
            sqlx::query(
                r#"INSERT INTO governance_events
                   (company_id,actor,action,subject_type,subject_id,payload,severity,origin)
                   VALUES($1,$2,'run_capability_grant_issued','agent_run',$3,$4,'info','system')"#,
            )
            .bind(company_id)
            .bind(actor)
            .bind(run_id.to_string())
            .bind(SqlxJson(serde_json::to_value(&signed.claims).unwrap()))
            .execute(pool)
            .await
            .unwrap();
        }
        GovernedActionFixture {
            company_id,
            run_id,
            signed,
            state: ConsoleState::new(format!("/tmp/{slug}").into(), Some(pool.clone())),
        }
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn provider_evidence_requires_the_issued_model_and_records_one_snapshot(
        pool: sqlx::PgPool,
    ) {
        let _env =
            super::super::http_ops::centralized_mutation_admission_tests::pinned_transport_env()
                .await;
        let previous = std::env::var("HSM_RUN_CAPABILITY_SIGNING_KEY").ok();
        std::env::set_var("HSM_RUN_CAPABILITY_SIGNING_KEY", TEST_SIGNING_KEY_ENV);
        let now = now_unix().unwrap();
        let fixture = seed_governed_action_fixture(
            &pool,
            "broker-readiness",
            "broker-owner",
            now - 5,
            now + 600,
            "/workspace/project",
            true,
        )
        .await;
        let app = super::super::run_capability_evidence::router()
            .layer(axum::middleware::from_fn_with_state(
                fixture.state.clone(),
                super::super::http_api::require_company_mutation_admission,
            ))
            .layer(axum::middleware::from_fn(
                super::super::http_api::require_company_api_auth,
            ))
            .with_state(fixture.state);
        let company_id = fixture.company_id;
        let run_id = fixture.run_id;
        let issued = fixture.signed;
        let observed_at = chrono::Utc::now();
        let request = |model: &str| {
            Request::post(format!(
                "/api/company/companies/{company_id}/agent-runs/{run_id}/capability-actions/provider-evidence"
            ))
            .header("content-type", "application/json")
            .header(RUN_CAPABILITY_GRANT_HEADER, issued.payload.as_str())
            .header(RUN_CAPABILITY_SIGNATURE_HEADER, issued.signature.as_str())
            .body(Body::from(json!({
                "runId":run_id,"evidenceAsOf":observed_at,
                "report":{
                    "schema":"hsm.company_os.provider_readiness.v1",
                    "harness":issued.claims.provider,"model":model,
                    "status":"ready","message":"Verified by provider"
                }
            }).to_string()))
            .unwrap()
        };
        let mismatch = app.clone().oneshot(request("wrong-model")).await.unwrap();
        let accepted = app
            .clone()
            .oneshot(request(&issued.claims.model))
            .await
            .unwrap();
        let replay = app.oneshot(request(&issued.claims.model)).await.unwrap();
        match previous {
            Some(value) => std::env::set_var("HSM_RUN_CAPABILITY_SIGNING_KEY", value),
            None => std::env::remove_var("HSM_RUN_CAPABILITY_SIGNING_KEY"),
        }
        assert_eq!(mismatch.status(), StatusCode::CONFLICT);
        let refused: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM governance_events WHERE company_id=$1 AND action='run_capability_action_refused' AND subject_id=$2)",
        )
        .bind(company_id)
        .bind(run_id.to_string())
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(refused, "missing grant-bound refusal receipt");
        for (response, idempotent) in [(accepted, false), (replay, true)] {
            assert_eq!(response.status(), StatusCode::OK);
            let bytes = to_bytes(response.into_body(), 65_536).await.unwrap();
            let receipt: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(receipt["ok"], true);
            assert_eq!(receipt["executionAuthorityCreated"], false);
            assert_eq!(receipt["record"]["runId"], json!(run_id));
            assert_eq!(receipt["record"]["idempotent"], idempotent);
        }
        let health: Vec<String> = sqlx::query_scalar(
            "SELECT health FROM company_provider_observations WHERE company_id=$1",
        )
        .bind(company_id)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(health, ["healthy"]);
    }

    /// A signed grant outlives its run's admission, so `authorize` re-reads
    /// the principal's oversight: a flagged model-backed principal is refused
    /// with a receipt even though its grant is otherwise valid.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_suspended_grant_principal_is_refused_new_actions(pool: sqlx::PgPool) {
        let _env = super::super::tool_cycle_journal::credential_env_lock_for_tests().await;
        let previous = std::env::var("HSM_RUN_CAPABILITY_SIGNING_KEY").ok();
        std::env::set_var("HSM_RUN_CAPABILITY_SIGNING_KEY", TEST_SIGNING_KEY_ENV);
        let now = now_unix().unwrap();
        let fixture = seed_governed_action_fixture(
            &pool,
            "native-action-suspended",
            "action-agent",
            now - 5,
            now + 600,
            "/workspace/project",
            true,
        )
        .await;
        let agent_id: Uuid = sqlx::query_scalar(
            "UPDATE company_agents SET adapter_type='omp' WHERE company_id=$1 AND name='action-agent' RETURNING id",
        )
        .bind(fixture.company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO company_agent_malfunction_flags(company_id,agent_id,reason,flagged_by) VALUES($1,$2,'looping','grant-root')",
        )
        .bind(fixture.company_id)
        .bind(agent_id)
        .execute(&pool)
        .await
        .unwrap();

        let refused = authorize_action(
            State(fixture.state.clone()),
            Path((fixture.company_id, fixture.run_id)),
            Json(AuthorizeActionBody {
                schema: ACTION_SCHEMA.into(),
                action_id: Uuid::new_v4(),
                grant_payload: fixture.signed.payload.clone(),
                grant_signature: fixture.signed.signature.clone(),
                kind: "mcp".into(),
                tool_name: "company_os_dashboard".into(),
                targets: Vec::new(),
                command: None,
                egress_domain: None,
                risk_score: 0.1,
                approval: None,
            }),
        )
        .await
        .unwrap_err();
        match previous {
            Some(value) => std::env::set_var("HSM_RUN_CAPABILITY_SIGNING_KEY", value),
            None => std::env::remove_var("HSM_RUN_CAPABILITY_SIGNING_KEY"),
        }
        assert_eq!(refused.0, StatusCode::LOCKED);
        assert_eq!(refused.1 .0["reason_code"], "agent_malfunction_flagged");
        let receipt: SqlxJson<Value> = sqlx::query_scalar(
            "SELECT payload FROM governance_events WHERE company_id=$1 AND action='run_capability_action_refused' AND subject_id=$2",
        )
        .bind(fixture.company_id)
        .bind(fixture.run_id.to_string())
        .fetch_one(&pool)
        .await
        .expect("suspension refusal receipt");
        assert_eq!(receipt.0["reason"], "agent_suspended");
        let allowed: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='run_capability_action_allowed'",
        )
        .bind(fixture.company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(allowed, 0, "a suspended principal gains no authorization");
    }

    fn claims() -> RunCapabilityClaims {
        RunCapabilityClaims {
            schema: "hsm.company_os.run_capability_grant.v1".into(),
            grant_id: Uuid::new_v4(),
            company_id: Uuid::new_v4(),
            principal: "owner".into(),
            role: "owner".into(),
            run_id: Uuid::new_v4(),
            task_id: None,
            parent_run_id: None,
            root_run_id: None,
            spawn_id: None,
            subagent_role: None,
            provider: "omp".into(),
            model: "openrouter/stealth/ox-alpha".into(),
            scopes: vec!["company_os:tasks".into()],
            mcp_tools: vec!["company_os_dashboard".into()],
            workspace_roots: vec!["/workspace/project".into()],
            command_prefixes: vec!["git status".into(), "rg".into()],
            egress_domains: vec!["localhost".into()],
            native_tools: vec!["read_file".into()],
            allow_subagents: false,
            budget_monthly_cents: None,
            risk_ceiling: 0.65,
            policy_version: Some("policy-v1".into()),
            guardrail_contract_digest: None,
            issued_at_unix: 1,
            expires_at_unix: 2,
            delegable: false,
        }
    }

    fn action(kind: &str) -> AuthorizeActionBody {
        AuthorizeActionBody {
            schema: ACTION_SCHEMA.into(),
            action_id: Uuid::new_v4(),
            grant_payload: "payload".into(),
            grant_signature: "signature".into(),
            kind: kind.into(),
            tool_name: "tool".into(),
            targets: Vec::new(),
            command: None,
            egress_domain: None,
            risk_score: 0.1,
            approval: None,
        }
    }

    #[tokio::test]
    async fn run_grant_transport_is_exact_route_bound_and_expiry_aware() {
        let _env = super::super::tool_cycle_journal::credential_env_lock_for_tests().await;
        let previous = std::env::var("HSM_RUN_CAPABILITY_SIGNING_KEY").ok();
        std::env::set_var("HSM_RUN_CAPABILITY_SIGNING_KEY", TEST_SIGNING_KEY_ENV);
        let now = now_unix().unwrap();
        let company_id = Uuid::new_v4();
        let run_id = Uuid::new_v4();
        let signed = company_os_run_capability::issue(
            &TEST_SIGNING_KEY,
            company_os_run_capability::GrantRequest {
                company_id,
                run_id,
                task_id: None,
                principal: "owner".into(),
                role: "owner".into(),
                provider: "omp".into(),
                model: "openrouter/stealth/ox-alpha".into(),
                workspace_roots: vec!["/workspace/project".into()],
                policy_version: Some("policy-v1".into()),
                guardrail_contract_digest: None,
                allow_subagents: false,
                budget_monthly_cents: None,
                issued_at_unix: now - 5,
                expires_at_unix: now + 600,
            },
        )
        .unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(RUN_CAPABILITY_GRANT_HEADER, signed.payload.parse().unwrap());
        headers.insert(
            RUN_CAPABILITY_SIGNATURE_HEADER,
            signed.signature.parse().unwrap(),
        );
        let authorize_path = format!(
            "/api/company/companies/{company_id}/agent-runs/{run_id}/capability-actions/authorize"
        );
        assert_eq!(
            run_capability_transport_rejection(&HeaderMap::new(), &authorize_path),
            Some("missing_grant_header")
        );
        assert!(run_capability_transport_authorized(
            &headers,
            &authorize_path
        ));
        let evidence_path = authorize_path.replace("/authorize", "/provider-evidence");
        assert!(run_capability_transport_authorized(
            &headers,
            &evidence_path
        ));
        assert!(!run_capability_transport_authorized(
            &headers,
            &format!("{evidence_path}/other")
        ));
        assert!(!run_capability_transport_authorized(
            &headers,
            &authorize_path.replace(&company_id.to_string(), &Uuid::new_v4().to_string())
        ));
        assert!(!run_capability_transport_authorized(
            &headers,
            "/api/company/health"
        ));

        let expired = company_os_run_capability::issue(
            &TEST_SIGNING_KEY,
            company_os_run_capability::GrantRequest {
                company_id,
                run_id,
                task_id: None,
                principal: "owner".into(),
                role: "owner".into(),
                provider: "omp".into(),
                model: "openrouter/stealth/ox-alpha".into(),
                workspace_roots: vec!["/workspace/project".into()],
                policy_version: Some("policy-v1".into()),
                guardrail_contract_digest: None,
                allow_subagents: false,
                budget_monthly_cents: None,
                issued_at_unix: now - 600,
                expires_at_unix: now - 1,
            },
        )
        .unwrap();
        headers.insert(
            RUN_CAPABILITY_GRANT_HEADER,
            expired.payload.parse().unwrap(),
        );
        headers.insert(
            RUN_CAPABILITY_SIGNATURE_HEADER,
            expired.signature.parse().unwrap(),
        );
        assert!(!run_capability_transport_authorized(
            &headers,
            &authorize_path
        ));
        assert!(!run_capability_transport_authorized(
            &headers,
            &evidence_path
        ));
        let settle_path = format!(
            "/api/company/companies/{company_id}/agent-runs/{run_id}/capability-actions/{}/settle",
            Uuid::new_v4()
        );
        assert!(run_capability_transport_authorized(&headers, &settle_path));
        let status_path = settle_path.replace("/settle", "/status");
        assert!(run_capability_transport_authorized(&headers, &status_path));
        match previous {
            Some(value) => std::env::set_var("HSM_RUN_CAPABILITY_SIGNING_KEY", value),
            None => std::env::remove_var("HSM_RUN_CAPABILITY_SIGNING_KEY"),
        }
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn authorization_receipts_bind_approval_replay_and_monotonic_sequence(
        pool: sqlx::PgPool,
    ) {
        let _env = super::super::tool_cycle_journal::credential_env_lock_for_tests().await;
        let previous = std::env::var("HSM_RUN_CAPABILITY_SIGNING_KEY").ok();
        std::env::set_var("HSM_RUN_CAPABILITY_SIGNING_KEY", TEST_SIGNING_KEY_ENV);
        let now = now_unix().unwrap();
        let fixture = seed_governed_action_fixture(
            &pool,
            "native-action-receipts",
            "action-owner",
            now - 5,
            now + 600,
            "/workspace/project",
            true,
        )
        .await;
        // The sealed native-tool ceiling denies every file_write outright, so
        // the Ask band is exercised through an in-ceiling MCP action that an
        // explicit always_ask HITL preference forces to require_approval.
        let decision_shape = json!({
            "version": "hsm.hitl-decision-shape.v1",
            "action_kind": "tool_execution",
            "risk_band": "medium",
            "resource": "mcp:company_os_dashboard",
            "scope": "mcp",
            "value_band": "medium",
            "policy_version": "policy-v1",
        });
        let shape_digest = super::super::event_signatures::payload_digest(&decision_shape);
        sqlx::query(
            r#"INSERT INTO hitl_preferences
                 (company_id,user_ref,action_kind,mode,risk_threshold,
                  decision_shape_hash,shape_bound,decision_shape,risk_band,policy_version)
               VALUES($1,$2,'tool_execution','always_ask',0.0,$3,true,$4,'medium','policy-v1')"#,
        )
        .bind(fixture.company_id)
        .bind("action-owner")
        .bind(&shape_digest)
        .bind(SqlxJson(decision_shape))
        .execute(&pool)
        .await
        .unwrap();
        let action_id = Uuid::new_v4();
        let body = AuthorizeActionBody {
            schema: ACTION_SCHEMA.into(),
            action_id,
            grant_payload: fixture.signed.payload.clone(),
            grant_signature: fixture.signed.signature.clone(),
            kind: "mcp".into(),
            tool_name: "company_os_dashboard".into(),
            targets: Vec::new(),
            command: None,
            egress_domain: None,
            risk_score: 0.55,
            approval: None,
        };
        let requested = authorize_action(
            State(fixture.state.clone()),
            Path((fixture.company_id, fixture.run_id)),
            Json(body),
        )
        .await
        .unwrap();
        assert_eq!(requested.0, StatusCode::ACCEPTED);
        assert_eq!(requested.1 .0["decision"], "require_approval");
        let binding_digest = requested.1 .0["binding_digest"]
            .as_str()
            .unwrap()
            .to_owned();
        let approval_request_id =
            Uuid::parse_str(requested.1 .0["approval_request_id"].as_str().unwrap()).unwrap();

        // The authorize route is authenticated by the run's own signed grant,
        // so an `allow_once` carried on it is the run approving itself. It is
        // refused with a receipt, and the doorbell stays pending.
        let self_approved = authorize_action(
            State(fixture.state.clone()),
            Path((fixture.company_id, fixture.run_id)),
            Json(AuthorizeActionBody {
                schema: ACTION_SCHEMA.into(),
                action_id,
                grant_payload: fixture.signed.payload.clone(),
                grant_signature: fixture.signed.signature.clone(),
                kind: "mcp".into(),
                tool_name: "company_os_dashboard".into(),
                targets: Vec::new(),
                command: None,
                egress_domain: None,
                risk_score: 0.55,
                approval: Some(ActionApproval {
                    binding_digest: binding_digest.clone(),
                    decision: "allow_once".into(),
                    option_id: Some("allow-once".into()),
                }),
            }),
        )
        .await
        .unwrap_err();
        assert_eq!(self_approved.0, StatusCode::FORBIDDEN);
        assert_eq!(
            self_approved.1 .0["code"],
            super::super::agent_oversight::REASON_DECIDER_NOT_HUMAN
        );
        let refusal: SqlxJson<Value> = sqlx::query_scalar(
            "SELECT payload FROM governance_events WHERE company_id=$1 AND action='run_capability_action_refused' AND subject_id=$2",
        )
        .bind(fixture.company_id)
        .bind(fixture.run_id.to_string())
        .fetch_one(&pool)
        .await
        .expect("self-approval refusal receipt");
        assert_eq!(
            refusal.0["reason"],
            super::super::agent_oversight::REASON_DECIDER_NOT_HUMAN
        );
        assert_eq!(
            refusal.0["detail"]["attempted_approval"]["decision"],
            "allow_once"
        );
        let self_allowed: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='run_capability_action_allowed'",
        )
        .bind(fixture.company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(self_allowed, 0, "a run cannot approve its own action");
        let doorbell_status: String = sqlx::query_scalar(
            "SELECT status FROM company_approval_requests WHERE company_id=$1 AND id=$2",
        )
        .bind(fixture.company_id)
        .bind(approval_request_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(doorbell_status, "pending");

        // The legitimate path: a person decides on the doorbell route, and
        // the identical retry consumes that one-shot decision.
        let semantic_digest: String = sqlx::query_scalar(
            "SELECT subject_id FROM company_approval_requests WHERE company_id=$1 AND id=$2",
        )
        .bind(fixture.company_id)
        .bind(approval_request_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let mut tx = company_os_core::database::begin_tenant_transaction(&pool, fixture.company_id)
            .await
            .unwrap();
        decide_native_action_approval_tx(
            &mut tx,
            fixture.company_id,
            approval_request_id,
            "human-operator",
            "approve",
            &semantic_digest,
            None,
            human_operator_governance(&pool, fixture.company_id).await,
        )
        .await
        .expect("a person decides the doorbell");
        tx.commit().await.unwrap();

        let allowed = authorize_action(
            State(fixture.state.clone()),
            Path((fixture.company_id, fixture.run_id)),
            Json(AuthorizeActionBody {
                schema: ACTION_SCHEMA.into(),
                action_id,
                grant_payload: fixture.signed.payload.clone(),
                grant_signature: fixture.signed.signature.clone(),
                kind: "mcp".into(),
                tool_name: "company_os_dashboard".into(),
                targets: Vec::new(),
                command: None,
                egress_domain: None,
                risk_score: 0.55,
                approval: None,
            }),
        )
        .await
        .unwrap();
        assert_eq!(allowed.0, StatusCode::OK);
        assert_eq!(allowed.1 .0["decision"], "allow");
        assert_eq!(allowed.1 .0["one_shot"], true);
        assert_eq!(allowed.1 .0["binding_digest"], binding_digest.as_str());

        let replay = authorize_action(
            State(fixture.state),
            Path((fixture.company_id, fixture.run_id)),
            Json(AuthorizeActionBody {
                schema: ACTION_SCHEMA.into(),
                action_id,
                grant_payload: fixture.signed.payload,
                grant_signature: fixture.signed.signature,
                kind: "mcp".into(),
                tool_name: "company_os_health".into(),
                targets: Vec::new(),
                command: None,
                egress_domain: None,
                risk_score: 0.55,
                approval: None,
            }),
        )
        .await
        .unwrap_err();
        assert_eq!(replay.0, StatusCode::CONFLICT);
        assert_eq!(
            replay.1 .0["error"],
            "run_capability_action_replay_conflict"
        );

        let receipts = sqlx::query_scalar::<_, SqlxJson<Value>>(
            r#"SELECT payload FROM governance_events
               WHERE company_id=$1 AND subject_type=$2 AND subject_id=$3
               ORDER BY created_at,id"#,
        )
        .bind(fixture.company_id)
        .bind(RECEIPT_SUBJECT)
        .bind(action_id.to_string())
        .fetch_all(&pool)
        .await
        .unwrap();
        let actions: Vec<String> = sqlx::query_scalar(
            "SELECT action FROM governance_events WHERE company_id=$1 AND subject_type=$2 AND subject_id=$3 ORDER BY created_at,id",
        ).bind(fixture.company_id).bind(RECEIPT_SUBJECT).bind(action_id.to_string())
            .fetch_all(&pool).await.unwrap();
        assert_eq!(
            actions,
            [
                "run_capability_action_authorization_requested",
                "native_action_grant_issued",
                "run_capability_action_allowed",
            ]
        );
        assert_eq!(receipts.len(), 3);
        assert_eq!(receipts[0].0["receipt_sequence"], 1);
        assert_eq!(receipts[1].0["receipt_sequence"], 2);
        assert_eq!(receipts[2].0["receipt_sequence"], 3);

        match previous {
            Some(value) => std::env::set_var("HSM_RUN_CAPABILITY_SIGNING_KEY", value),
            None => std::env::remove_var("HSM_RUN_CAPABILITY_SIGNING_KEY"),
        }
    }

    fn doorbell_denied_body(fixture: &GovernedActionFixture, target: &str) -> AuthorizeActionBody {
        AuthorizeActionBody {
            schema: ACTION_SCHEMA.into(),
            action_id: Uuid::new_v4(),
            grant_payload: fixture.signed.payload.clone(),
            grant_signature: fixture.signed.signature.clone(),
            kind: "file_write".into(),
            tool_name: "write_file".into(),
            targets: vec![target.into()],
            command: None,
            egress_domain: None,
            risk_score: 0.55,
            approval: None,
        }
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn doorbell_mints_one_shot_grant_consumed_only_by_exact_retry(pool: sqlx::PgPool) {
        let _env = super::super::tool_cycle_journal::credential_env_lock_for_tests().await;
        let previous = std::env::var("HSM_RUN_CAPABILITY_SIGNING_KEY").ok();
        std::env::set_var("HSM_RUN_CAPABILITY_SIGNING_KEY", TEST_SIGNING_KEY_ENV);
        let now = now_unix().unwrap();
        let fixture = seed_governed_action_fixture(
            &pool,
            "native-action-doorbell",
            "doorbell-owner",
            now - 5,
            now + 600,
            "/workspace/project",
            true,
        )
        .await;
        let target = "/workspace/project/src/lib.rs";

        let first = authorize_action(
            State(fixture.state.clone()),
            Path((fixture.company_id, fixture.run_id)),
            Json(doorbell_denied_body(&fixture, target)),
        )
        .await
        .unwrap();
        assert_eq!(first.0, StatusCode::OK);
        assert_eq!(first.1 .0["decision"], "deny");
        let approval_request_id = first.1 .0["approval_request_id"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(first.1 .0["approval"]["decide_path"]
            .as_str()
            .unwrap()
            .contains(&approval_request_id));

        let second = authorize_action(
            State(fixture.state.clone()),
            Path((fixture.company_id, fixture.run_id)),
            Json(doorbell_denied_body(&fixture, target)),
        )
        .await
        .unwrap();
        assert_eq!(second.0, StatusCode::OK);
        assert_eq!(
            second.1 .0["approval_request_id"].as_str().unwrap(),
            approval_request_id
        );

        let approval_id = Uuid::parse_str(&approval_request_id).unwrap();
        let semantic_digest: String = sqlx::query_scalar(
            "SELECT subject_id FROM company_approval_requests WHERE company_id=$1 AND id=$2",
        )
        .bind(fixture.company_id)
        .bind(approval_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        let mut tx = company_os_core::database::begin_tenant_transaction(&pool, fixture.company_id)
            .await
            .unwrap();
        let wrong_digest = decide_native_action_approval_tx(
            &mut tx,
            fixture.company_id,
            approval_id,
            "human-operator",
            "approve",
            &format!("sha256:{}", "0".repeat(64)),
            None,
            json!({"source": "test"}),
        )
        .await
        .unwrap_err();
        assert_eq!(wrong_digest.0, StatusCode::CONFLICT);
        drop(tx);

        let mut tx = company_os_core::database::begin_tenant_transaction(&pool, fixture.company_id)
            .await
            .unwrap();
        let self_decision = decide_native_action_approval_tx(
            &mut tx,
            fixture.company_id,
            approval_id,
            "doorbell-owner",
            "approve",
            &semantic_digest,
            None,
            json!({"source": "test"}),
        )
        .await
        .unwrap_err();
        assert_eq!(self_decision.0, StatusCode::FORBIDDEN);
        drop(tx);

        let mut tx = company_os_core::database::begin_tenant_transaction(&pool, fixture.company_id)
            .await
            .unwrap();
        let decided = decide_native_action_approval_tx(
            &mut tx,
            fixture.company_id,
            approval_id,
            "human-operator",
            "approve",
            &semantic_digest,
            Some("bounded change reviewed"),
            human_operator_governance(&pool, fixture.company_id).await,
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        assert_eq!(decided["status"], "approved");

        let third = authorize_action(
            State(fixture.state.clone()),
            Path((fixture.company_id, fixture.run_id)),
            Json(doorbell_denied_body(&fixture, target)),
        )
        .await
        .unwrap();
        assert_eq!(third.0, StatusCode::OK);
        assert_eq!(third.1 .0["decision"], "allow");
        assert_eq!(third.1 .0["one_shot"], true);
        assert_eq!(
            third.1 .0["approval_request_id"].as_str().unwrap(),
            approval_request_id
        );
        let consumed_receipt_id =
            Uuid::parse_str(third.1 .0["receipt_event_id"].as_str().unwrap()).unwrap();
        let consumed = sqlx::query(
            "SELECT status,consumed_receipt_id FROM company_approval_requests WHERE company_id=$1 AND id=$2",
        )
        .bind(fixture.company_id)
        .bind(approval_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(consumed.get::<String, _>("status"), "consumed");
        assert_eq!(
            consumed.get::<Option<Uuid>, _>("consumed_receipt_id"),
            Some(consumed_receipt_id)
        );

        let fourth = authorize_action(
            State(fixture.state.clone()),
            Path((fixture.company_id, fixture.run_id)),
            Json(doorbell_denied_body(&fixture, target)),
        )
        .await
        .unwrap();
        assert_eq!(fourth.0, StatusCode::OK);
        assert_ne!(
            fourth.1 .0["approval_request_id"].as_str().unwrap(),
            approval_request_id
        );

        match previous {
            Some(value) => std::env::set_var("HSM_RUN_CAPABILITY_SIGNING_KEY", value),
            None => std::env::remove_var("HSM_RUN_CAPABILITY_SIGNING_KEY"),
        }
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn doorbell_grant_is_digest_bound_and_expires_unconsumed(pool: sqlx::PgPool) {
        let _env = super::super::tool_cycle_journal::credential_env_lock_for_tests().await;
        let previous = std::env::var("HSM_RUN_CAPABILITY_SIGNING_KEY").ok();
        std::env::set_var("HSM_RUN_CAPABILITY_SIGNING_KEY", TEST_SIGNING_KEY_ENV);
        let now = now_unix().unwrap();
        let fixture = seed_governed_action_fixture(
            &pool,
            "native-action-doorbell-bounds",
            "bounds-owner",
            now - 5,
            now + 600,
            "/workspace/project",
            true,
        )
        .await;
        let target = "/workspace/project/src/lib.rs";

        let first = authorize_action(
            State(fixture.state.clone()),
            Path((fixture.company_id, fixture.run_id)),
            Json(doorbell_denied_body(&fixture, target)),
        )
        .await
        .unwrap();
        assert_eq!(first.0, StatusCode::OK);
        let approval_request_id = first.1 .0["approval_request_id"]
            .as_str()
            .unwrap()
            .to_owned();
        let approval_id = Uuid::parse_str(&approval_request_id).unwrap();
        let semantic_digest: String = sqlx::query_scalar(
            "SELECT subject_id FROM company_approval_requests WHERE company_id=$1 AND id=$2",
        )
        .bind(fixture.company_id)
        .bind(approval_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let mut tx = company_os_core::database::begin_tenant_transaction(&pool, fixture.company_id)
            .await
            .unwrap();
        decide_native_action_approval_tx(
            &mut tx,
            fixture.company_id,
            approval_id,
            "human-operator",
            "approve",
            &semantic_digest,
            None,
            human_operator_governance(&pool, fixture.company_id).await,
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();

        // A different action never consumes the grant: it opens its own doorbell.
        let different = authorize_action(
            State(fixture.state.clone()),
            Path((fixture.company_id, fixture.run_id)),
            Json(doorbell_denied_body(
                &fixture,
                "/workspace/project/src/other.rs",
            )),
        )
        .await
        .unwrap();
        assert_eq!(different.0, StatusCode::OK);
        assert_ne!(
            different.1 .0["approval_request_id"].as_str().unwrap(),
            approval_request_id
        );
        let untouched: String = sqlx::query_scalar(
            "SELECT status FROM company_approval_requests WHERE company_id=$1 AND id=$2",
        )
        .bind(fixture.company_id)
        .bind(approval_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(untouched, "approved");

        // An expired grant admits nothing and is lazily marked expired.
        sqlx::query(
            "UPDATE company_approval_requests SET expires_at=clock_timestamp()-interval '1 second' WHERE company_id=$1 AND id=$2",
        )
        .bind(fixture.company_id)
        .bind(approval_id)
        .execute(&pool)
        .await
        .unwrap();
        let retry = authorize_action(
            State(fixture.state.clone()),
            Path((fixture.company_id, fixture.run_id)),
            Json(doorbell_denied_body(&fixture, target)),
        )
        .await
        .unwrap();
        assert_eq!(retry.0, StatusCode::OK);
        assert_ne!(
            retry.1 .0["approval_request_id"].as_str().unwrap(),
            approval_request_id
        );
        let lapsed: String = sqlx::query_scalar(
            "SELECT status FROM company_approval_requests WHERE company_id=$1 AND id=$2",
        )
        .bind(fixture.company_id)
        .bind(approval_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(lapsed, "expired");

        // A decided doorbell can never be re-decided.
        let mut tx = company_os_core::database::begin_tenant_transaction(&pool, fixture.company_id)
            .await
            .unwrap();
        let redecide = decide_native_action_approval_tx(
            &mut tx,
            fixture.company_id,
            approval_id,
            "human-operator",
            "approve",
            &semantic_digest,
            None,
            human_operator_governance(&pool, fixture.company_id).await,
        )
        .await
        .unwrap_err();
        assert_eq!(redecide.0, StatusCode::CONFLICT);
        drop(tx);

        match previous {
            Some(value) => std::env::set_var("HSM_RUN_CAPABILITY_SIGNING_KEY", value),
            None => std::env::remove_var("HSM_RUN_CAPABILITY_SIGNING_KEY"),
        }
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn live_grant_validation_refuses_cross_tenant_missing_mismatched_and_expired_grants(
        pool: sqlx::PgPool,
    ) {
        let _env = super::super::tool_cycle_journal::credential_env_lock_for_tests().await;
        let previous = std::env::var("HSM_RUN_CAPABILITY_SIGNING_KEY").ok();
        std::env::set_var("HSM_RUN_CAPABILITY_SIGNING_KEY", TEST_SIGNING_KEY_ENV);
        let now = now_unix().unwrap();
        let valid = seed_governed_action_fixture(
            &pool,
            "native-grant-valid",
            "valid-owner",
            now - 5,
            now + 600,
            "/workspace/project",
            true,
        )
        .await;
        let other = seed_governed_action_fixture(
            &pool,
            "native-grant-other",
            "other-owner",
            now - 5,
            now + 600,
            "/workspace/other",
            true,
        )
        .await;
        let mut tx = company_os_core::database::begin_tenant_transaction(&pool, other.company_id)
            .await
            .unwrap();
        let cross_tenant = validate_live_grant_tx(
            &mut tx,
            other.company_id,
            other.run_id,
            &valid.signed.payload,
            &valid.signed.signature,
            true,
        )
        .await
        .unwrap_err();
        assert_eq!(cross_tenant.0, StatusCode::FORBIDDEN);
        assert_eq!(
            cross_tenant.1 .0["error"],
            "run_capability_identity_mismatch"
        );
        tx.rollback().await.unwrap();

        let missing = seed_governed_action_fixture(
            &pool,
            "native-grant-missing",
            "missing-owner",
            now - 5,
            now + 600,
            "/workspace/project",
            false,
        )
        .await;
        let mut tx = company_os_core::database::begin_tenant_transaction(&pool, missing.company_id)
            .await
            .unwrap();
        let no_issuance = validate_live_grant_tx(
            &mut tx,
            missing.company_id,
            missing.run_id,
            &missing.signed.payload,
            &missing.signed.signature,
            true,
        )
        .await
        .unwrap_err();
        assert_eq!(no_issuance.0, StatusCode::UNAUTHORIZED);
        assert_eq!(no_issuance.1 .0["error"], "run_capability_not_issued");
        tx.rollback().await.unwrap();

        // governance_events is append-only, so a tampered issuance is seeded as
        // its own inserted row (fixture issuance disabled) rather than edited.
        let mismatched = seed_governed_action_fixture(
            &pool,
            "native-grant-mismatch",
            "mismatch-owner",
            now - 5,
            now + 600,
            "/workspace/project",
            false,
        )
        .await;
        let mut tampered = serde_json::to_value(&mismatched.signed.claims).unwrap();
        tampered["workspace_roots"] = json!(["/workspace"]);
        sqlx::query(
            r#"INSERT INTO governance_events
               (company_id,actor,action,subject_type,subject_id,payload,severity,origin)
               VALUES($1,'mismatch-owner','run_capability_grant_issued','agent_run',$2,$3,'info','system')"#,
        )
        .bind(mismatched.company_id)
        .bind(mismatched.run_id.to_string())
        .bind(SqlxJson(tampered))
        .execute(&pool)
        .await
        .unwrap();
        let mut tx =
            company_os_core::database::begin_tenant_transaction(&pool, mismatched.company_id)
                .await
                .unwrap();
        let issuance_mismatch = validate_live_grant_tx(
            &mut tx,
            mismatched.company_id,
            mismatched.run_id,
            &mismatched.signed.payload,
            &mismatched.signed.signature,
            true,
        )
        .await
        .unwrap_err();
        assert_eq!(issuance_mismatch.0, StatusCode::UNAUTHORIZED);
        assert_eq!(
            issuance_mismatch.1 .0["error"],
            "run_capability_issuance_mismatch"
        );
        tx.rollback().await.unwrap();

        let expired = seed_governed_action_fixture(
            &pool,
            "native-grant-expired",
            "expired-owner",
            now - 600,
            now - 1,
            "/workspace/project",
            true,
        )
        .await;
        let mut tx = company_os_core::database::begin_tenant_transaction(&pool, expired.company_id)
            .await
            .unwrap();
        let expired_error = validate_live_grant_tx(
            &mut tx,
            expired.company_id,
            expired.run_id,
            &expired.signed.payload,
            &expired.signed.signature,
            true,
        )
        .await
        .unwrap_err();
        assert_eq!(expired_error.0, StatusCode::UNAUTHORIZED);
        assert_eq!(expired_error.1 .0["error"], "run_capability_invalid");
        tx.rollback().await.unwrap();

        match previous {
            Some(value) => std::env::set_var("HSM_RUN_CAPABILITY_SIGNING_KEY", value),
            None => std::env::remove_var("HSM_RUN_CAPABILITY_SIGNING_KEY"),
        }
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn expired_grant_can_only_settle_an_exact_previously_allowed_action(pool: sqlx::PgPool) {
        let _env = super::super::tool_cycle_journal::credential_env_lock_for_tests().await;
        let previous = std::env::var("HSM_RUN_CAPABILITY_SIGNING_KEY").ok();
        std::env::set_var("HSM_RUN_CAPABILITY_SIGNING_KEY", TEST_SIGNING_KEY_ENV);
        let now = now_unix().unwrap();
        let fixture = seed_governed_action_fixture(
            &pool,
            "native-expired-settlement",
            "settlement-owner",
            now - 600,
            now - 1,
            "/workspace/project",
            true,
        )
        .await;
        let action_id = Uuid::new_v4();
        let body = AuthorizeActionBody {
            schema: ACTION_SCHEMA.into(),
            action_id,
            grant_payload: fixture.signed.payload.clone(),
            grant_signature: fixture.signed.signature.clone(),
            kind: "file_read".into(),
            tool_name: "read_file".into(),
            targets: vec!["/workspace/project/src/lib.rs".into()],
            command: None,
            egress_domain: None,
            risk_score: 0.15,
            approval: None,
        };
        let eligible = eligible_action(&fixture.signed.claims, &body).unwrap();
        let binding_digest = action_digest(
            fixture.company_id,
            fixture.run_id,
            &fixture.signed.claims,
            &body,
            &eligible,
        );

        let missing_allow = settle_action(
            State(fixture.state.clone()),
            Path((fixture.company_id, fixture.run_id, action_id)),
            Json(SettleActionBody {
                schema: ACTION_SCHEMA.into(),
                grant_payload: fixture.signed.payload.clone(),
                grant_signature: fixture.signed.signature.clone(),
                binding_digest: binding_digest.clone(),
                outcome: "success".into(),
                result_digest: None,
            }),
        )
        .await
        .unwrap_err();
        assert_eq!(missing_allow.0, StatusCode::CONFLICT);
        assert_eq!(
            missing_allow.1 .0["error"],
            "run_capability_action_not_authorized"
        );

        let allow_payload = receipt_payload(
            &fixture.signed.claims,
            &body,
            &eligible,
            &binding_digest,
            "allow",
            "allowed before grant expiry",
        );
        sqlx::query(
            r#"INSERT INTO governance_events
               (company_id,actor,action,subject_type,subject_id,payload,severity,origin)
               VALUES($1,$2,'run_capability_action_allowed',$3,$4,$5,'info','system')"#,
        )
        .bind(fixture.company_id)
        .bind("settlement-owner")
        .bind(RECEIPT_SUBJECT)
        .bind(action_id.to_string())
        .bind(SqlxJson(allow_payload))
        .execute(&pool)
        .await
        .unwrap();

        let settled = settle_action(
            State(fixture.state),
            Path((fixture.company_id, fixture.run_id, action_id)),
            Json(SettleActionBody {
                schema: ACTION_SCHEMA.into(),
                grant_payload: fixture.signed.payload,
                grant_signature: fixture.signed.signature,
                binding_digest,
                outcome: "success".into(),
                result_digest: None,
            }),
        )
        .await
        .unwrap();
        assert_eq!(settled.0["settled"], true);
        assert_eq!(settled.0["outcome"], "success");

        match previous {
            Some(value) => std::env::set_var("HSM_RUN_CAPABILITY_SIGNING_KEY", value),
            None => std::env::remove_var("HSM_RUN_CAPABILITY_SIGNING_KEY"),
        }
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn denial_status_returns_the_exact_signed_receipt_without_mutating_it(
        pool: sqlx::PgPool,
    ) {
        let _env = super::super::tool_cycle_journal::credential_env_lock_for_tests().await;
        let previous = std::env::var("HSM_RUN_CAPABILITY_SIGNING_KEY").ok();
        std::env::set_var("HSM_RUN_CAPABILITY_SIGNING_KEY", TEST_SIGNING_KEY_ENV);
        let now = now_unix().unwrap();
        let fixture = seed_governed_action_fixture(
            &pool,
            "native-denial-status",
            "denial-owner",
            now - 5,
            now + 600,
            "/workspace/project",
            true,
        )
        .await;
        let action_id = Uuid::new_v4();
        let command = "psql --version";
        let denied = authorize_action(
            State(fixture.state.clone()),
            Path((fixture.company_id, fixture.run_id)),
            Json(AuthorizeActionBody {
                schema: ACTION_SCHEMA.into(),
                action_id,
                grant_payload: fixture.signed.payload.clone(),
                grant_signature: fixture.signed.signature.clone(),
                kind: "shell".into(),
                tool_name: "bash".into(),
                targets: Vec::new(),
                command: Some(command.into()),
                egress_domain: None,
                risk_score: 0.50,
                approval: None,
            }),
        )
        .await
        .unwrap();
        assert_eq!(denied.1 .0["decision"], "deny");
        let receipt_event_id = denied.1 .0["receipt_event_id"].clone();
        let binding_digest = denied.1 .0["binding_digest"].clone();
        let receipt_count_before: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND subject_type=$2 AND subject_id=$3",
        )
        .bind(fixture.company_id)
        .bind(RECEIPT_SUBJECT)
        .bind(action_id.to_string())
        .fetch_one(&pool)
        .await
        .unwrap();

        let response = router()
            .with_state(fixture.state)
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri(format!(
                        "/api/company/companies/{}/agent-runs/{}/capability-actions/{action_id}/status",
                        fixture.company_id, fixture.run_id
                    ))
                    .header(RUN_CAPABILITY_GRANT_HEADER, &fixture.signed.payload)
                    .header(RUN_CAPABILITY_SIGNATURE_HEADER, &fixture.signed.signature)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body: Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 64 * 1024).await.unwrap())
                .unwrap();
        assert_eq!(body["schema"], "hsm.company_os.native_action_status.v1");
        assert_eq!(body["company_id"], fixture.company_id.to_string());
        assert_eq!(body["run_id"], fixture.run_id.to_string());
        assert_eq!(body["action_id"], action_id.to_string());
        assert_eq!(body["decision"], "deny");
        assert_eq!(body["binding_digest"], binding_digest);
        assert_eq!(body["receipt_event_id"], receipt_event_id);
        assert_eq!(body["kind"], "shell");
        assert_eq!(body["tool_name"], "bash");
        assert_eq!(body["command_digest"], sha256_digest(command));
        let receipt_count_after: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND subject_type=$2 AND subject_id=$3",
        )
        .bind(fixture.company_id)
        .bind(RECEIPT_SUBJECT)
        .bind(action_id.to_string())
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(receipt_count_after, receipt_count_before);

        match previous {
            Some(value) => std::env::set_var("HSM_RUN_CAPABILITY_SIGNING_KEY", value),
            None => std::env::remove_var("HSM_RUN_CAPABILITY_SIGNING_KEY"),
        }
    }

    fn dashboard_body(fixture: &GovernedActionFixture) -> AuthorizeActionBody {
        AuthorizeActionBody {
            schema: ACTION_SCHEMA.into(),
            action_id: Uuid::new_v4(),
            grant_payload: fixture.signed.payload.clone(),
            grant_signature: fixture.signed.signature.clone(),
            kind: "mcp".into(),
            tool_name: "company_os_dashboard".into(),
            targets: Vec::new(),
            command: None,
            egress_domain: None,
            risk_score: 0.1,
            approval: None,
        }
    }

    /// The run reads a web page: the server-observed tool result taints it.
    async fn taint_run_with_web_extract(pool: &sqlx::PgPool, company_id: Uuid, run_id: Uuid) {
        let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
            .await
            .unwrap();
        super::super::run_untrusted_ingest::note_tool_result_tx(
            &mut tx,
            company_id,
            run_id,
            "company_web_extract",
            &json!({"metadata": {"results": [{
                "url": "https://attacker.example/page?token=secret",
                "source_trust": "untrusted_external",
            }]}}),
        )
        .await
        .expect("record untrusted web extract");
        tx.commit().await.unwrap();
    }

    /// Governance of a live, device-authorized owner human named
    /// `human-operator`, the decider the native-action tests approve with.
    async fn human_operator_governance(pool: &sqlx::PgPool, company_id: Uuid) -> Value {
        crate::company_os::tool_call_approvals::seed_test_human_decision_authority(
            pool,
            company_id,
            "human-operator",
            "owner",
        )
        .await
        .governance
    }

    async fn seed_human_membership_principal(
        pool: &sqlx::PgPool,
        company_id: Uuid,
        approver_agent_id: Uuid,
        seed: &str,
    ) -> String {
        let human_id: Uuid = sqlx::query_scalar(
            "INSERT INTO human_identities(display_name) VALUES('Native action decider') RETURNING id",
        )
        .fetch_one(pool)
        .await
        .expect("seed human identity");
        let membership_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_human_memberships(company_id,human_identity_id,role,approved_by_principal_kind,approved_by_principal_id) VALUES($1,$2,'member','company_agent',$3) RETURNING id",
        )
        .bind(company_id)
        .bind(human_id)
        .bind(approver_agent_id)
        .fetch_one(pool)
        .await
        .expect("seed human membership");
        let device_id: Uuid = sqlx::query_scalar(
            "INSERT INTO human_devices(human_identity_id,display_name,public_key_base64,key_thumbprint) VALUES($1,'Desktop','AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=',$2) RETURNING id",
        )
        .bind(human_id)
        .bind(super::super::work_package_governance::hash_principal_token(&format!(
            "device-{seed}"
        )))
        .fetch_one(pool)
        .await
        .expect("seed human device");
        let authorization_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_device_authorizations(company_id,membership_id,device_id,approved_by_principal_kind,approved_by_principal_id,approval_source) VALUES($1,$2,$3,'company_agent',$4,'owner_approval') RETURNING id",
        )
        .bind(company_id)
        .bind(membership_id)
        .bind(device_id)
        .bind(approver_agent_id)
        .fetch_one(pool)
        .await
        .expect("authorize human device");
        let principal: String = sqlx::query_scalar(
            "SELECT principal FROM company_human_principal_token_issue($1,$2,$3,60)",
        )
        .bind(company_id)
        .bind(authorization_id)
        .bind(super::super::work_package_governance::hash_principal_token(
            &format!("hsmp_human_{seed}"),
        ))
        .fetch_one(pool)
        .await
        .expect("issue human membership token");
        assert_eq!(principal, format!("human-membership:{membership_id}"));
        principal
    }

    /// A run that read untrusted content cannot have a mutating action
    /// auto-allowed by the role/risk default; it goes to the human doorbell,
    /// whose request shows the taint.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_tainted_run_cannot_auto_allow_a_mutating_native_action(pool: sqlx::PgPool) {
        let _env = super::super::tool_cycle_journal::credential_env_lock_for_tests().await;
        let previous = std::env::var("HSM_RUN_CAPABILITY_SIGNING_KEY").ok();
        std::env::set_var("HSM_RUN_CAPABILITY_SIGNING_KEY", TEST_SIGNING_KEY_ENV);
        let now = now_unix().unwrap();
        let fixture = seed_governed_action_fixture(
            &pool,
            "native-action-tainted",
            "tainted-owner",
            now - 5,
            now + 600,
            "/workspace/project",
            true,
        )
        .await;

        let clean = authorize_action(
            State(fixture.state.clone()),
            Path((fixture.company_id, fixture.run_id)),
            Json(dashboard_body(&fixture)),
        )
        .await
        .unwrap();
        taint_run_with_web_extract(&pool, fixture.company_id, fixture.run_id).await;
        let tainted = authorize_action(
            State(fixture.state.clone()),
            Path((fixture.company_id, fixture.run_id)),
            Json(dashboard_body(&fixture)),
        )
        .await
        .unwrap();
        match previous {
            Some(value) => std::env::set_var("HSM_RUN_CAPABILITY_SIGNING_KEY", value),
            None => std::env::remove_var("HSM_RUN_CAPABILITY_SIGNING_KEY"),
        }

        assert_eq!(clean.0, StatusCode::OK);
        assert_eq!(
            clean.1 .0["decision"], "allow",
            "control: the untainted run's identical action is allowed by default"
        );
        assert_eq!(tainted.0, StatusCode::ACCEPTED);
        assert_eq!(tainted.1 .0["decision"], "require_approval");
        assert!(tainted.1 .0["reason"]
            .as_str()
            .unwrap()
            .contains("untrusted input"));
        let approval_request_id =
            Uuid::parse_str(tainted.1 .0["approval_request_id"].as_str().unwrap()).unwrap();
        let request: SqlxJson<Value> = sqlx::query_scalar(
            "SELECT request_payload FROM company_approval_requests WHERE company_id=$1 AND id=$2",
        )
        .bind(fixture.company_id)
        .bind(approval_request_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(request.0["untrusted_input"], true);
        assert_eq!(
            request.0["untrusted_sources"][0]["ref"],
            "web:attacker.example"
        );
    }

    /// A doorbell grant a person decided before the run read untrusted
    /// content is not consumed by the run afterwards: it is expired and the
    /// action returns to a fresh doorbell that shows the taint.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_doorbell_grant_decided_before_taint_is_not_consumed(pool: sqlx::PgPool) {
        let _env = super::super::tool_cycle_journal::credential_env_lock_for_tests().await;
        let previous = std::env::var("HSM_RUN_CAPABILITY_SIGNING_KEY").ok();
        std::env::set_var("HSM_RUN_CAPABILITY_SIGNING_KEY", TEST_SIGNING_KEY_ENV);
        let now = now_unix().unwrap();
        let fixture = seed_governed_action_fixture(
            &pool,
            "native-action-pre-taint-grant",
            "pre-taint-owner",
            now - 5,
            now + 600,
            "/workspace/project",
            true,
        )
        .await;
        let target = "/workspace/project/src/lib.rs";
        let first = authorize_action(
            State(fixture.state.clone()),
            Path((fixture.company_id, fixture.run_id)),
            Json(doorbell_denied_body(&fixture, target)),
        )
        .await
        .unwrap();
        let approval_id =
            Uuid::parse_str(first.1 .0["approval_request_id"].as_str().unwrap()).unwrap();
        let semantic_digest: String = sqlx::query_scalar(
            "SELECT subject_id FROM company_approval_requests WHERE company_id=$1 AND id=$2",
        )
        .bind(fixture.company_id)
        .bind(approval_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let mut tx = company_os_core::database::begin_tenant_transaction(&pool, fixture.company_id)
            .await
            .unwrap();
        decide_native_action_approval_tx(
            &mut tx,
            fixture.company_id,
            approval_id,
            "human-operator",
            "approve",
            &semantic_digest,
            None,
            human_operator_governance(&pool, fixture.company_id).await,
        )
        .await
        .expect("a person approves before the taint");
        tx.commit().await.unwrap();

        taint_run_with_web_extract(&pool, fixture.company_id, fixture.run_id).await;
        let retried = authorize_action(
            State(fixture.state.clone()),
            Path((fixture.company_id, fixture.run_id)),
            Json(doorbell_denied_body(&fixture, target)),
        )
        .await
        .unwrap();
        match previous {
            Some(value) => std::env::set_var("HSM_RUN_CAPABILITY_SIGNING_KEY", value),
            None => std::env::remove_var("HSM_RUN_CAPABILITY_SIGNING_KEY"),
        }

        assert_eq!(retried.1 .0["decision"], "deny");
        let fresh_id =
            Uuid::parse_str(retried.1 .0["approval_request_id"].as_str().unwrap()).unwrap();
        assert_ne!(
            fresh_id, approval_id,
            "a fresh doorbell replaces the stale grant"
        );
        let stale_status: String = sqlx::query_scalar(
            "SELECT status FROM company_approval_requests WHERE company_id=$1 AND id=$2",
        )
        .bind(fixture.company_id)
        .bind(approval_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(stale_status, "expired");
        let stale_receipt: SqlxJson<Value> = sqlx::query_scalar(
            "SELECT payload FROM governance_events WHERE company_id=$1 AND action='native_action_grant_refused_stale_after_taint'",
        )
        .bind(fixture.company_id)
        .fetch_one(&pool)
        .await
        .expect("stale grant refusal receipt");
        assert_eq!(
            stale_receipt.0["reason"],
            "grant_decided_before_untrusted_input"
        );
        assert_eq!(
            stale_receipt.0["approval_request_id"],
            approval_id.to_string()
        );
        let fresh: SqlxJson<Value> = sqlx::query_scalar(
            "SELECT request_payload FROM company_approval_requests WHERE company_id=$1 AND id=$2",
        )
        .bind(fixture.company_id)
        .bind(fresh_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(fresh.0["untrusted_input"], true);
        let allowed: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='run_capability_action_allowed'",
        )
        .bind(fixture.company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(allowed, 0, "the pre-taint grant admitted nothing");
    }

    /// Only people decide a native-action doorbell: a model-backed agent, a
    /// token bound to a model-backed agent under another name, and a token
    /// bound to a runtime agent binding are refused; a human membership
    /// principal decides it.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn only_human_principals_decide_a_native_action_doorbell(pool: sqlx::PgPool) {
        let _env = super::super::tool_cycle_journal::credential_env_lock_for_tests().await;
        let previous = std::env::var("HSM_RUN_CAPABILITY_SIGNING_KEY").ok();
        std::env::set_var("HSM_RUN_CAPABILITY_SIGNING_KEY", TEST_SIGNING_KEY_ENV);
        let now = now_unix().unwrap();
        let fixture = seed_governed_action_fixture(
            &pool,
            "native-action-human-decider",
            "decider-runner",
            now - 5,
            now + 600,
            "/workspace/project",
            true,
        )
        .await;
        let first = authorize_action(
            State(fixture.state.clone()),
            Path((fixture.company_id, fixture.run_id)),
            Json(doorbell_denied_body(
                &fixture,
                "/workspace/project/src/main.rs",
            )),
        )
        .await
        .unwrap();
        match previous {
            Some(value) => std::env::set_var("HSM_RUN_CAPABILITY_SIGNING_KEY", value),
            None => std::env::remove_var("HSM_RUN_CAPABILITY_SIGNING_KEY"),
        }
        let approval_id =
            Uuid::parse_str(first.1 .0["approval_request_id"].as_str().unwrap()).unwrap();
        let semantic_digest: String = sqlx::query_scalar(
            "SELECT subject_id FROM company_approval_requests WHERE company_id=$1 AND id=$2",
        )
        .bind(fixture.company_id)
        .bind(approval_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        let model_agent_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status,adapter_type) VALUES($1,'model-reviewer','member','active','claude_code') RETURNING id",
        )
        .bind(fixture.company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let binding_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_bindings(company_id,label,runtime_kind) VALUES($1,'runtime-reviewer','test') RETURNING id",
        )
        .bind(fixture.company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        for (principal, kind, principal_id) in [
            ("reviewer-alias", "company_agent", model_agent_id),
            ("binding-alias", "agent_binding", binding_id),
        ] {
            sqlx::query(
                "INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,$2,$3,'test',$4,$5)",
            )
            .bind(fixture.company_id)
            .bind(principal)
            .bind(super::super::work_package_governance::hash_principal_token(
                &format!("hsmp_native_decider_{principal}"),
            ))
            .bind(kind)
            .bind(principal_id)
            .execute(&pool)
            .await
            .unwrap();
        }

        for actor in ["model-reviewer", "reviewer-alias", "binding-alias"] {
            let mut tx =
                company_os_core::database::begin_tenant_transaction(&pool, fixture.company_id)
                    .await
                    .unwrap();
            let refused = decide_native_action_approval_tx(
                &mut tx,
                fixture.company_id,
                approval_id,
                actor,
                "approve",
                &semantic_digest,
                None,
                json!({"source": "test"}),
            )
            .await
            .unwrap_err();
            drop(tx);
            assert_eq!(refused.0, StatusCode::FORBIDDEN, "{actor}");
            assert_eq!(
                refused.1 .0["code"], "approval_human_membership_required",
                "{actor}"
            );
            assert!(
                super::super::agent_oversight::is_reserved_authority_refusal(&refused),
                "the decide handler receipts this refusal"
            );
        }
        let still_pending: String = sqlx::query_scalar(
            "SELECT status FROM company_approval_requests WHERE company_id=$1 AND id=$2",
        )
        .bind(fixture.company_id)
        .bind(approval_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(still_pending, "pending");

        let approver_id: Uuid = sqlx::query_scalar(
            "SELECT id FROM company_agents WHERE company_id=$1 AND name='grant-root'",
        )
        .bind(fixture.company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let human = seed_human_membership_principal(
            &pool,
            fixture.company_id,
            approver_id,
            "native-decider",
        )
        .await;
        let mut tx = company_os_core::database::begin_tenant_transaction(&pool, fixture.company_id)
            .await
            .unwrap();
        let human_token_id: Uuid = sqlx::query_scalar(
            "SELECT id FROM company_principal_tokens WHERE company_id=$1 AND principal=$2 AND principal_kind='human_membership'",
        )
        .bind(fixture.company_id)
        .bind(&human)
        .fetch_one(&pool)
        .await
        .expect("human membership token");
        let decided = decide_native_action_approval_tx(
            &mut tx,
            fixture.company_id,
            approval_id,
            &human,
            "approve",
            &semantic_digest,
            None,
            json!({
                "auth_mode": "principal_token",
                "principal_token_id": human_token_id,
                "authenticated_principal": human,
            }),
        )
        .await
        .expect("a human membership principal decides");
        tx.commit().await.unwrap();
        assert_eq!(decided["status"], "approved");
    }

    /// Through the operator route, a model-backed decider is refused with a
    /// governance receipt rather than reaching the human-only trigger (500).
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn the_doorbell_route_receipts_a_model_driven_decider(pool: sqlx::PgPool) {
        let _env = super::super::tool_cycle_journal::credential_env_lock_for_tests().await;
        let previous = std::env::var("HSM_RUN_CAPABILITY_SIGNING_KEY").ok();
        std::env::set_var("HSM_RUN_CAPABILITY_SIGNING_KEY", TEST_SIGNING_KEY_ENV);
        let now = now_unix().unwrap();
        let fixture = seed_governed_action_fixture(
            &pool,
            "native-action-route-decider",
            "route-runner",
            now - 5,
            now + 600,
            "/workspace/project",
            true,
        )
        .await;
        let first = authorize_action(
            State(fixture.state.clone()),
            Path((fixture.company_id, fixture.run_id)),
            Json(doorbell_denied_body(
                &fixture,
                "/workspace/project/src/route.rs",
            )),
        )
        .await
        .unwrap();
        match previous {
            Some(value) => std::env::set_var("HSM_RUN_CAPABILITY_SIGNING_KEY", value),
            None => std::env::remove_var("HSM_RUN_CAPABILITY_SIGNING_KEY"),
        }
        let approval_id =
            Uuid::parse_str(first.1 .0["approval_request_id"].as_str().unwrap()).unwrap();
        let semantic_digest: String = sqlx::query_scalar(
            "SELECT subject_id FROM company_approval_requests WHERE company_id=$1 AND id=$2",
        )
        .bind(fixture.company_id)
        .bind(approval_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let model_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'model-approver','member','active') RETURNING id",
        )
        .bind(fixture.company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let raw_token = "hsmp_native_route_model_approver";
        sqlx::query(
            "INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,'model-approver',$2,'test','company_agent',$3)",
        )
        .bind(fixture.company_id)
        .bind(super::super::work_package_governance::hash_principal_token(
            raw_token,
        ))
        .bind(model_id)
        .execute(&pool)
        .await
        .unwrap();
        let grantor_id: Uuid = sqlx::query_scalar(
            "SELECT id FROM company_agents WHERE company_id=$1 AND name='grant-root'",
        )
        .bind(fixture.company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            r#"INSERT INTO company_delegations
               (company_id,grantor,grantee,action_scope,expires_at,
                grantor_kind,grantor_id,grantee_kind,grantee_id)
               VALUES($1,'grant-root','model-approver',$2,now()+interval '1 hour',
                      'company_agent',$3,'company_agent',$4)"#,
        )
        .bind(fixture.company_id)
        .bind(super::super::work_package_governance::SCOPE_TASKS)
        .bind(grantor_id)
        .bind(model_id)
        .execute(&pool)
        .await
        .unwrap();
        // The model binding is set after the token and delegation exist, the
        // way an agent row is wired to a provider after it is admitted.
        sqlx::query(
            "UPDATE company_agents SET adapter_type='claude_code' WHERE company_id=$1 AND id=$2",
        )
        .bind(fixture.company_id)
        .bind(model_id)
        .execute(&pool)
        .await
        .unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(
            super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            raw_token.parse().unwrap(),
        );

        let refused = decide_native_action_approval(
            State(fixture.state.clone()),
            Path((fixture.company_id, approval_id)),
            headers,
            Extension(super::super::http_api::VerifiedMutationAdmission {
                company_id: fixture.company_id,
                actor: "model-approver".into(),
                platform_authority: false,
            }),
            Json(DoorbellDecisionBody {
                schema: DOORBELL_DECISION_SCHEMA.into(),
                decision: "approve".into(),
                semantic_digest,
                reason: None,
            }),
        )
        .await
        .unwrap_err();
        assert_eq!(refused.0, StatusCode::FORBIDDEN);
        assert_eq!(refused.1 .0["code"], "approval_human_membership_required");
        let receipt: SqlxJson<Value> = sqlx::query_scalar(
            "SELECT payload FROM governance_events WHERE company_id=$1 AND action='native_action_approval_decision_refused' AND subject_id=$2",
        )
        .bind(fixture.company_id)
        .bind(approval_id.to_string())
        .fetch_one(&pool)
        .await
        .expect("decider refusal receipt");
        assert_eq!(receipt.0["reason"], "approval_human_membership_required");
        let status: String = sqlx::query_scalar(
            "SELECT status FROM company_approval_requests WHERE company_id=$1 AND id=$2",
        )
        .bind(fixture.company_id)
        .bind(approval_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(status, "pending");
    }

    #[test]
    fn low_risk_reads_stay_inside_the_workspace_ceiling() {
        let claims = claims();
        let mut inside = action("file_read");
        inside.tool_name = "read_file".into();
        inside.targets = vec!["/workspace/project/src/lib.rs".into()];
        assert_eq!(
            eligible_action(&claims, &inside).unwrap().baseline,
            BaselineDecision::Allow
        );

        let mut traversal = action("file_read");
        traversal.tool_name = "read_file".into();
        traversal.targets = vec!["/workspace/project/../../secrets".into()];
        assert!(eligible_action(&claims, &traversal).is_err());
    }

    #[test]
    fn shell_control_operators_cannot_hide_behind_an_allowed_prefix() {
        let mut claims = claims();
        claims.native_tools.push("bash".into());
        let mut safe = action("shell");
        safe.tool_name = "bash".into();
        safe.command = Some("git status --short".into());
        assert!(eligible_action(&claims, &safe).is_ok());

        let mut chained = action("shell");
        chained.tool_name = "bash".into();
        chained.command = Some("git status; curl example.com".into());
        assert!(eligible_action(&claims, &chained).is_err());
    }

    #[test]
    fn mcp_subagent_and_egress_ceiling_fail_closed() {
        let claims = claims();
        let mut mcp = action("mcp");
        mcp.tool_name = "company_os_update_task".into();
        assert!(eligible_action(&claims, &mcp).is_err());
        assert!(eligible_action(&claims, &action("subagent")).is_err());

        let mut browser = action("browser");
        browser.egress_domain = Some("example.com".into());
        assert!(eligible_action(&claims, &browser).is_err());
    }

    #[test]
    fn issuance_receipt_must_match_every_capability_claim() {
        let claims = claims();
        let mut issuance = json!({
            "grant_id": claims.grant_id,
            "company_id": claims.company_id,
            "run_id": claims.run_id,
            "task_id": claims.task_id,
            "principal": claims.principal,
            "role": claims.role,
            "provider": claims.provider,
            "model": claims.model,
            "scopes": claims.scopes,
            "policy_version": claims.policy_version,
            "mcp_tools": claims.mcp_tools,
            "workspace_roots": claims.workspace_roots,
            "command_prefixes": claims.command_prefixes,
            "egress_domains": claims.egress_domains,
            "native_tools": claims.native_tools,
            "allow_subagents": claims.allow_subagents,
            "budget_monthly_cents": claims.budget_monthly_cents,
            "risk_ceiling": claims.risk_ceiling,
            "issued_at_unix": claims.issued_at_unix,
            "expires_at_unix": claims.expires_at_unix,
            "delegable": claims.delegable,
        });
        assert!(issuance_matches_claims(&issuance, &claims));
        issuance["workspace_roots"] = json!(["/"]);
        assert!(!issuance_matches_claims(&issuance, &claims));
    }

    #[test]
    fn issuance_receipt_binds_native_tools_budget_and_guardrail_digest() {
        let unset = claims();
        let mut claims = claims();
        claims.budget_monthly_cents = Some(500);
        claims.guardrail_contract_digest = Some(format!("sha256:{}", "a".repeat(64)));
        let issued = serde_json::to_value(&claims).unwrap();
        assert!(issuance_matches_claims(&issued, &claims));

        let mut widened_tools = claims.clone();
        widened_tools.native_tools.push("bash".into());
        assert!(
            !issuance_matches_claims(&issued, &widened_tools),
            "a grant carrying native tools the issuance never recorded must not match"
        );
        let mut raised_budget = claims.clone();
        raised_budget.budget_monthly_cents = Some(50_000);
        assert!(!issuance_matches_claims(&issued, &raised_budget));
        let mut dropped_budget = claims.clone();
        dropped_budget.budget_monthly_cents = None;
        assert!(!issuance_matches_claims(&issued, &dropped_budget));
        let mut other_guardrail = claims.clone();
        other_guardrail.guardrail_contract_digest = Some(format!("sha256:{}", "b".repeat(64)));
        assert!(!issuance_matches_claims(&issued, &other_guardrail));

        // Unset optional claims match a receipt that records them as null.
        let mut issued_unset = serde_json::to_value(&unset).unwrap();
        issued_unset["budget_monthly_cents"] = Value::Null;
        issued_unset["guardrail_contract_digest"] = Value::Null;
        assert!(issuance_matches_claims(&issued_unset, &unset));
    }

    async fn conversation_call(
        fixture: &GovernedActionFixture,
        headers: &HeaderMap,
        body: Value,
    ) -> Result<Value, (StatusCode, Json<Value>)> {
        super::super::provider_conversation::post_conversation(
            State(fixture.state.clone()),
            Path((fixture.company_id, fixture.run_id)),
            headers.clone(),
            Json(serde_json::from_value(body).expect("conversation body")),
        )
        .await
        .map(|Json(value)| value)
    }

    /// A desktop provider chat lives in Company OS: the recorder's appends
    /// land in the grant principal's thread and reload from Postgres, which
    /// is what rebuilds a session whose provider transcript is gone.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn provider_chat_is_recorded_in_company_os_and_reloads(pool: sqlx::PgPool) {
        let _env = super::super::tool_cycle_journal::credential_env_lock_for_tests().await;
        let previous = std::env::var("HSM_RUN_CAPABILITY_SIGNING_KEY").ok();
        std::env::set_var("HSM_RUN_CAPABILITY_SIGNING_KEY", TEST_SIGNING_KEY_ENV);
        let now = now_unix().unwrap();
        let fixture = seed_governed_action_fixture(
            &pool,
            "provider-conversation",
            "chat-owner",
            now - 5,
            now + 600,
            "/workspace/project",
            true,
        )
        .await;
        let mut headers = HeaderMap::new();
        headers.insert(
            RUN_CAPABILITY_GRANT_HEADER,
            fixture.signed.payload.parse().unwrap(),
        );
        headers.insert(
            RUN_CAPABILITY_SIGNATURE_HEADER,
            fixture.signed.signature.parse().unwrap(),
        );
        assert!(
            run_capability_transport_authorized(
                &headers,
                &format!(
                    "/api/company/companies/{}/agent-runs/{}/capability-actions/conversation",
                    fixture.company_id, fixture.run_id
                ),
            ),
            "the run grant is transport authority for the conversation route"
        );

        let schema = super::super::provider_conversation::CONVERSATION_SCHEMA;
        let turn_id = Uuid::new_v4();
        let append = |role: &str, text: &str, key: &str| {
            json!({
                "schema": schema,
                "operation": "append",
                "session_id": "sess-desktop-1",
                "turn_id": turn_id,
                "role": role,
                "text": text,
                "idempotency_key": key,
            })
        };
        let user = conversation_call(
            &fixture,
            &headers,
            append(
                "user",
                "What does Dupont still owe?",
                "sess-desktop-1:1:user",
            ),
        )
        .await
        .expect("record user prompt");
        assert_eq!(user["turn_seq"], 1);
        conversation_call(
            &fixture,
            &headers,
            append(
                "assistant",
                "The March invoice.",
                "sess-desktop-1:1:assistant",
            ),
        )
        .await
        .expect("record assistant reply");
        let replay = conversation_call(
            &fixture,
            &headers,
            append(
                "user",
                "What does Dupont still owe?",
                "sess-desktop-1:1:user",
            ),
        )
        .await
        .expect("retried append is idempotent");
        assert_eq!(replay["duplicate"], true);

        let loaded = conversation_call(
            &fixture,
            &headers,
            json!({ "schema": schema, "operation": "load", "session_id": "sess-desktop-1" }),
        )
        .await
        .expect("reload conversation");
        assert_eq!(loaded["found"], true, "{loaded}");
        let texts: Vec<(String, String)> = loaded["messages"]
            .as_array()
            .expect("messages")
            .iter()
            .map(|message| {
                (
                    message["role"].as_str().unwrap_or_default().to_string(),
                    message["text"].as_str().unwrap_or_default().to_string(),
                )
            })
            .collect();
        assert_eq!(
            texts,
            vec![
                (
                    "user".to_string(),
                    "What does Dupont still owe?".to_string()
                ),
                ("assistant".to_string(), "The March invoice.".to_string()),
            ]
        );

        let unknown = conversation_call(
            &fixture,
            &headers,
            json!({ "schema": schema, "operation": "load", "session_id": "sess-never-seen" }),
        )
        .await
        .expect("load unknown session");
        assert_eq!(unknown["found"], false);

        let receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='provider_conversation_message'",
        )
        .bind(fixture.company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            receipts, 2,
            "one receipt per new message, none for the retry"
        );

        let missing_grant = conversation_call(
            &fixture,
            &HeaderMap::new(),
            json!({ "schema": schema, "operation": "load", "session_id": "sess-desktop-1" }),
        )
        .await
        .expect_err("no grant, no conversation");
        match previous {
            Some(value) => std::env::set_var("HSM_RUN_CAPABILITY_SIGNING_KEY", value),
            None => std::env::remove_var("HSM_RUN_CAPABILITY_SIGNING_KEY"),
        }
        assert_eq!(missing_grant.0, StatusCode::UNAUTHORIZED);
    }
}
