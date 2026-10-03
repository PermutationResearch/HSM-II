//! Authenticated, idempotent bidirectional run-control contract.
//!
//! Transport implementations may map this contract onto MCP, WebSocket, or
//! an in-process channel.  The protocol deliberately returns typed refusal for
//! provider capabilities the current adapter cannot perform.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

pub const RUNTIME_CONTROL_SCHEMA_V1: &str = "hsm.company_os.runtime_control.v1";
pub const CONTEXT_INSPECTION_SCHEMA_V1: &str = "hsm.company_os.context_inspection.v1";
pub const REWIND_PREVIEW_SCHEMA_V1: &str = "hsm.company_os.rewind_preview.v1";
pub const PERMISSION_PROVENANCE_SCHEMA_V1: &str = "hsm.company_os.permission_provenance.v1";
pub const PERMISSION_PREVIEW_SCHEMA_V1: &str = "hsm.company_os.permission_preview.v1";
pub const MCP_LIFECYCLE_SCHEMA_V1: &str = "hsm.company_os.mcp_lifecycle.v1";
pub const TASK_PROGRESS_SCHEMA_V1: &str = "hsm.company_os.task_progress.v1";
pub const STREAM_RULE_INTERVENTION_SCHEMA_V1: &str = "hsm.company_os.stream_rule_intervention.v1";

const MAX_STREAM_RULES: usize = 16;
const MAX_STREAM_RULE_BYTES: usize = 2 * 1024;
const MAX_STREAM_RULE_REASON_BYTES: usize = 2 * 1024;
const MAX_STREAM_RULE_TOTAL_BYTES: usize = 12 * 1024;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum StreamRuleMode {
    Append,
    Replace,
}

impl StreamRuleMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Append => "append",
            Self::Replace => "replace",
        }
    }
}

/// A revision-fenced rule mutation delivered while a run is streaming.
///
/// `append` adds rules to the stream's active intervention set. `replace`
/// supersedes only earlier stream-time interventions; it cannot rewrite the
/// immutable admission prompt or expand the run's capabilities.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct StreamRuleIntervention {
    pub schema: String,
    pub mode: StreamRuleMode,
    pub expected_revision: u64,
    pub rules: Vec<String>,
    pub reason: String,
}

impl StreamRuleIntervention {
    pub fn validate(&self) -> Result<(), String> {
        if self.schema != STREAM_RULE_INTERVENTION_SCHEMA_V1 {
            return Err("stream rule intervention schema is unsupported".into());
        }
        if self.rules.is_empty() || self.rules.len() > MAX_STREAM_RULES {
            return Err(format!(
                "stream rule intervention requires 1..={MAX_STREAM_RULES} rules"
            ));
        }
        let mut total_bytes = 0usize;
        for rule in &self.rules {
            let trimmed = rule.trim();
            if trimmed.is_empty() || trimmed.len() > MAX_STREAM_RULE_BYTES {
                return Err(format!(
                    "each stream rule must be non-empty and at most {MAX_STREAM_RULE_BYTES} bytes"
                ));
            }
            if trimmed
                .chars()
                .any(|value| value.is_control() && value != '\n' && value != '\t')
            {
                return Err("stream rules cannot contain control characters".into());
            }
            total_bytes = total_bytes.saturating_add(trimmed.len());
        }
        let reason = self.reason.trim();
        if reason.is_empty() || reason.len() > MAX_STREAM_RULE_REASON_BYTES {
            return Err(format!(
                "stream rule intervention reason must be non-empty and at most {MAX_STREAM_RULE_REASON_BYTES} bytes"
            ));
        }
        if reason
            .chars()
            .any(|value| value.is_control() && value != '\n' && value != '\t')
        {
            return Err("stream rule intervention reason cannot contain control characters".into());
        }
        if total_bytes.saturating_add(reason.len()) > MAX_STREAM_RULE_TOTAL_BYTES {
            return Err(format!(
                "stream rule intervention exceeds the {MAX_STREAM_RULE_TOTAL_BYTES} byte total"
            ));
        }
        Ok(())
    }

    #[must_use]
    pub fn digest(&self) -> String {
        let canonical = canonical_json(&serde_json::to_value(self).unwrap_or_else(|_| Value::Null));
        format!(
            "sha256:{:x}",
            Sha256::digest(canonical.to_string().as_bytes())
        )
    }

    #[must_use]
    pub fn render_for_worker(&self, revision: u64) -> String {
        let effect = match self.mode {
            StreamRuleMode::Append => "Append these rules to the active stream-time rules.",
            StreamRuleMode::Replace => "Replace prior stream-time rules with exactly these rules.",
        };
        let rules = self
            .rules
            .iter()
            .map(|rule| format!("- {}", rule.trim()))
            .collect::<Vec<_>>()
            .join("\n");
        format!(
            "[Company OS stream-time rule intervention]\nrevision: {revision}\nmode: {}\nreason: {}\n{effect}\nRules:\n{rules}\nApply this intervention before any subsequent reasoning, tool call, or output. It cannot grant capabilities or override higher-authority policy.",
            self.mode.as_str(),
            self.reason.trim(),
        )
    }
}

/// Redaction-safe context accounting returned by `inspect_context`.  The
/// fields are intentionally structured so a UI can show accounting without
/// having to parse provider-specific prompts or transcripts.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct ContextInspection {
    pub schema: String,
    pub run_id: Uuid,
    pub system_prompt: Value,
    pub tools: Value,
    pub deferred_tools: Value,
    pub memory: Value,
    pub messages: Value,
    pub attachments: Value,
    pub model_window: Option<i64>,
    pub reserved_output_budget: Option<i64>,
    pub compaction: Value,
}

impl ContextInspection {
    pub fn validate(&self) -> Result<(), String> {
        if self.schema != CONTEXT_INSPECTION_SCHEMA_V1 {
            return Err("context inspection schema is unsupported".into());
        }
        if self.run_id.is_nil() {
            return Err("context inspection run_id must be non-nil".into());
        }
        if self.model_window.is_some_and(|value| value < 0)
            || self.reserved_output_budget.is_some_and(|value| value < 0)
        {
            return Err("context inspection token budgets must be non-negative".into());
        }
        Ok(())
    }
}

/// Read-only rewind candidates. Applying one remains a separate, governed
/// operation; this envelope only describes the snapshots/points that the
/// current run can prove are available.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct RewindPreview {
    pub schema: String,
    pub run_id: Uuid,
    pub preview_id: String,
    pub available: bool,
    pub points: Value,
}

impl RewindPreview {
    pub fn validate(&self) -> Result<(), String> {
        if self.schema != REWIND_PREVIEW_SCHEMA_V1 {
            return Err("rewind preview schema is unsupported".into());
        }
        if self.run_id.is_nil() {
            return Err("rewind preview run_id must be non-nil".into());
        }
        if self.preview_id.trim().is_empty() || self.preview_id.len() > 256 {
            return Err("rewind preview preview_id is missing or too long".into());
        }
        if !self.points.is_object() {
            return Err("rewind preview points must be an object".into());
        }
        Ok(())
    }
}

/// Server-owned explanation for a permission preview or decision.  A
/// permission result without this provenance is not actionable evidence.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct PermissionDecisionProvenance {
    pub schema: String,
    pub scope: String,
    pub source: String,
    pub reason: String,
    pub expires_at_ms: Option<i64>,
    pub input_digest: String,
    /// `temporary` approvals are bounded to the current operation; permanent
    /// grants must point at a separately governed policy record.
    pub classification: String,
}

impl PermissionDecisionProvenance {
    pub fn validate(&self) -> Result<(), String> {
        if self.schema != PERMISSION_PROVENANCE_SCHEMA_V1 {
            return Err("permission provenance schema is unsupported".into());
        }
        for (name, value) in [
            ("scope", self.scope.as_str()),
            ("source", self.source.as_str()),
            ("reason", self.reason.as_str()),
            ("input_digest", self.input_digest.as_str()),
        ] {
            if value.trim().is_empty() || value.len() > 512 {
                return Err(format!(
                    "permission provenance {name} is missing or too long"
                ));
            }
        }
        match self.classification.as_str() {
            "temporary" | "permanent" => {}
            _ => return Err("permission provenance classification is unsupported".into()),
        }
        if self.expires_at_ms.is_some_and(|value| value < 0) {
            return Err("permission provenance expiry must be non-negative".into());
        }
        Ok(())
    }
}

/// Server-owned, read-only explanation of the permission decision that would
/// be applied to one tool invocation.  The preview deliberately carries the
/// input digest rather than the raw input so callers can compare a decision
/// with a pending request without leaking credentials or private context.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct PermissionPreview {
    pub schema: String,
    pub run_id: Uuid,
    pub tool_name: String,
    pub decision: String,
    pub allowed: bool,
    pub provenance: PermissionDecisionProvenance,
}

impl PermissionPreview {
    pub fn validate(&self) -> Result<(), String> {
        if self.schema != PERMISSION_PREVIEW_SCHEMA_V1 {
            return Err("permission preview schema is unsupported".into());
        }
        if self.run_id.is_nil() {
            return Err("permission preview run_id must be non-nil".into());
        }
        if self.tool_name.trim().is_empty() || self.tool_name.len() > 256 {
            return Err("permission preview tool_name is missing or too long".into());
        }
        match self.decision.as_str() {
            "allow" if self.allowed => {}
            "deny" if !self.allowed => {}
            "awaiting_approval" if !self.allowed => {}
            _ => return Err("permission preview decision contradicts allowed".into()),
        }
        self.provenance.validate()
    }
}

/// Provider-neutral MCP connector lifecycle projection. OAuth tokens and
/// credential material never appear here; only status and opaque references do.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct McpLifecycleProjection {
    pub schema: String,
    pub connector_id: String,
    pub status: String,
    pub capabilities: Vec<String>,
    pub enabled: bool,
    pub reconnect_allowed: bool,
    pub oauth_state: String,
    pub resource_count: u64,
    pub prompt_count: u64,
    pub elicitation_pending: bool,
}

impl McpLifecycleProjection {
    pub fn validate(&self) -> Result<(), String> {
        if self.schema != MCP_LIFECYCLE_SCHEMA_V1 {
            return Err("MCP lifecycle schema is unsupported".into());
        }
        if self.connector_id.trim().is_empty() || self.connector_id.len() > 256 {
            return Err("MCP connector_id is missing or too long".into());
        }
        if self.status.trim().is_empty() || self.status.len() > 64 {
            return Err("MCP lifecycle status is missing or too long".into());
        }
        if self.capabilities.iter().any(|value| {
            value.trim().is_empty() || value.len() > 128 || value.chars().any(char::is_whitespace)
        }) {
            return Err("MCP lifecycle capabilities contain an invalid value".into());
        }
        if self.oauth_state.len() > 64 {
            return Err("MCP lifecycle OAuth state is too long".into());
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct TaskProgressProjection {
    pub schema: String,
    pub task_id: Uuid,
    pub run_id: Uuid,
    pub parent_run_id: Option<Uuid>,
    pub status: String,
    pub completed_steps: u64,
    pub total_steps: Option<u64>,
    pub output_refs: Vec<String>,
    pub stop_state: Option<String>,
    pub dependency_notifications: Vec<String>,
}

impl TaskProgressProjection {
    pub fn validate(&self) -> Result<(), String> {
        if self.schema != TASK_PROGRESS_SCHEMA_V1 {
            return Err("task progress schema is unsupported".into());
        }
        if self.task_id.is_nil() || self.run_id.is_nil() {
            return Err("task progress identities must be non-nil".into());
        }
        if self.completed_steps > self.total_steps.unwrap_or(u64::MAX) {
            return Err("task progress completed_steps exceeds total_steps".into());
        }
        if self.status.trim().is_empty() || self.status.len() > 64 {
            return Err("task progress status is missing or too long".into());
        }
        if self.output_refs.iter().any(|value| value.trim().is_empty())
            || self
                .dependency_notifications
                .iter()
                .any(|value| value.trim().is_empty())
        {
            return Err("task progress references cannot be blank".into());
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ControlOperation {
    Interrupt,
    CancelQueuedInput,
    InterveneRules,
    PermissionResponse,
    PermissionPreview,
    SetModel,
    InspectContext,
    RewindPreview,
    RewindApply,
    StopTask,
    McpStatus,
    McpReconnect,
    McpToggle,
    ElicitationResponse,
    /// Stop waiting on one in-flight tool call: the run continues against a
    /// permanent stub and the real result lands later. Payload: `call_id`,
    /// optional `reason`.
    DetachToolCall,
    /// Wait on a detached call again before the next model call. Payload:
    /// `call_id`.
    UndetachToolCall,
}

impl ControlOperation {
    pub fn capability(self) -> &'static str {
        match self {
            Self::DetachToolCall | Self::UndetachToolCall => "run:tool_detach",
            Self::Interrupt | Self::CancelQueuedInput => "run:interrupt",
            Self::InterveneRules => "run:rule_intervention",
            Self::PermissionResponse => "run:permission",
            Self::PermissionPreview => "run:permission_read",
            Self::SetModel => "run:model_change",
            Self::InspectContext => "run:context_read",
            Self::RewindPreview => "run:rewind_preview",
            Self::RewindApply => "run:rewind_apply",
            Self::StopTask => "task:stop",
            Self::McpStatus => "mcp:read",
            Self::McpReconnect | Self::McpToggle => "mcp:manage",
            Self::ElicitationResponse => "run:elicitation",
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct ControlPrincipal {
    pub subject: String,
    pub authority: String,
    pub capability: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct ControlAuthentication {
    pub scheme: String,
    pub key_id: String,
    /// Signature or MAC over the canonical request bytes.  The transport owns
    /// cryptographic verification; this value is never a bearer credential.
    pub proof: String,
    /// Digest of the complete control envelope excluding the transport proof
    /// and this field.  The HTTP admission still authenticates the caller;
    /// this digest binds that authenticated transport to the exact operation
    /// and payload rather than accepting an unrelated body with a valid
    /// header.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_digest: Option<String>,
    pub issued_at_ms: i64,
    pub expires_at_ms: i64,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct ControlRequest {
    pub schema: String,
    pub request_id: Uuid,
    pub run_id: Uuid,
    pub operation: ControlOperation,
    pub idempotency_key: String,
    pub principal: ControlPrincipal,
    pub authentication: ControlAuthentication,
    #[serde(default)]
    pub payload: Value,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct ControlResponse {
    pub schema: String,
    pub request_id: Uuid,
    pub run_id: Uuid,
    pub accepted: bool,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    pub capability: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receipt_event_id: Option<Uuid>,
    #[serde(default)]
    pub payload: Value,
}

impl ControlRequest {
    /// Return the canonical, non-secret digest that the transport must carry
    /// in `authentication.request_digest`. Authentication proofs are excluded
    /// because they are transport credentials and may rotate on an idempotent
    /// retry; the operation, principal, validity window, and payload remain
    /// fully bound.
    pub fn request_digest(&self) -> String {
        let canonical = json!({
            "schema": self.schema,
            "request_id": self.request_id,
            "run_id": self.run_id,
            "operation": self.operation,
            "idempotency_key": self.idempotency_key,
            "principal": self.principal,
            "authentication": {
                "scheme": self.authentication.scheme,
                "key_id": self.authentication.key_id,
                "issued_at_ms": self.authentication.issued_at_ms,
                "expires_at_ms": self.authentication.expires_at_ms,
            },
            "payload": canonical_json(&self.payload),
        });
        format!(
            "sha256:{:x}",
            Sha256::digest(canonical_json(&canonical).to_string().as_bytes())
        )
    }

    pub fn validate(&self, now_ms: i64) -> Result<(), String> {
        if self.schema != RUNTIME_CONTROL_SCHEMA_V1 {
            return Err("runtime control schema is unsupported".into());
        }
        if self.run_id.is_nil() || self.request_id.is_nil() {
            return Err("runtime control request ids must be non-nil".into());
        }
        if self.idempotency_key.trim().is_empty() || self.idempotency_key.len() > 256 {
            return Err("runtime control idempotency_key is missing or too long".into());
        }
        if self.principal.subject.trim().is_empty() || self.principal.authority.trim().is_empty() {
            return Err("runtime control principal is incomplete".into());
        }
        let expected = self.operation.clone().capability();
        if self.principal.capability != expected {
            return Err("runtime control principal capability contradicts operation".into());
        }
        if self.authentication.scheme.trim().is_empty()
            || self.authentication.key_id.trim().is_empty()
            || self.authentication.proof.trim().is_empty()
        {
            return Err("runtime control authentication proof is missing".into());
        }
        if self.authentication.expires_at_ms <= self.authentication.issued_at_ms
            || now_ms < self.authentication.issued_at_ms
            || now_ms > self.authentication.expires_at_ms
        {
            return Err("runtime control authentication window is invalid or expired".into());
        }
        if self.authentication.request_digest.as_deref() != Some(self.request_digest().as_str()) {
            return Err(
                "runtime control authentication request_digest does not bind this envelope".into(),
            );
        }
        self.validate_payload()?;
        Ok(())
    }

    /// Validate operation-specific shape before a transport can receipt a
    /// control.  The handler may still return a typed `unsupported_operation`
    /// refusal when no live provider executor is attached, but malformed model,
    /// permission, or connector controls must fail closed at the protocol
    /// boundary rather than becoming ambiguous receipts.
    fn validate_payload(&self) -> Result<(), String> {
        let required_string = |key: &str| {
            self.payload
                .get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty() && value.len() <= 256)
                .ok_or_else(|| format!("runtime control payload {key} is required"))
        };
        match &self.operation {
            ControlOperation::InterveneRules => {
                let intervention: StreamRuleIntervention =
                    serde_json::from_value(self.payload.clone()).map_err(|error| {
                        format!("stream rule intervention payload is invalid: {error}")
                    })?;
                intervention.validate()?;
            }
            ControlOperation::SetModel => {
                let binding = self
                    .payload
                    .get("host_model_binding")
                    .or_else(|| self.payload.get("model_binding"))
                    .ok_or_else(|| {
                        "model change requires an authenticated host_model_binding".to_string()
                    })?;
                let binding = super::host_model_binding::HostModelBinding::parse(binding, None)
                    .map_err(|error| format!("model change binding is invalid: {error}"))?;
                if binding.source == super::host_model_binding::SOURCE_COMPANY_ADOPTED_FALLBACK {
                    return Err(
                        "model change cannot invent or re-adopt a Company fallback at runtime"
                            .into(),
                    );
                }
            }
            ControlOperation::PermissionResponse => {
                let value = self.payload.get("permission").ok_or_else(|| {
                    "permission response requires permission provenance".to_string()
                })?;
                let provenance: PermissionDecisionProvenance =
                    serde_json::from_value(value.clone()).map_err(|error| {
                        format!("permission response provenance is invalid: {error}")
                    })?;
                provenance.validate()?;
            }
            ControlOperation::PermissionPreview => {
                let tool_name = self
                    .payload
                    .get("tool_name")
                    .or_else(|| self.payload.get("tool"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|value| !value.is_empty() && value.len() <= 256)
                    .ok_or_else(|| "permission preview requires a tool_name".to_string())?;
                if tool_name.chars().any(char::is_control) {
                    return Err("permission preview tool_name contains a control character".into());
                }
            }
            ControlOperation::McpReconnect
            | ControlOperation::McpToggle
            | ControlOperation::ElicitationResponse => {
                required_string("connector_id")?;
            }
            ControlOperation::RewindApply => {
                required_string("preview_id")?;
            }
            ControlOperation::DetachToolCall | ControlOperation::UndetachToolCall => {
                let call_id = required_string("call_id")?;
                if call_id.chars().any(char::is_control) {
                    return Err("tool detach call_id contains a control character".into());
                }
            }
            ControlOperation::Interrupt
            | ControlOperation::CancelQueuedInput
            | ControlOperation::InspectContext
            | ControlOperation::RewindPreview
            | ControlOperation::StopTask
            | ControlOperation::McpStatus => {}
        }
        Ok(())
    }

    pub fn typed_refusal(&self, error_code: &str, message: &str) -> ControlResponse {
        ControlResponse {
            schema: RUNTIME_CONTROL_SCHEMA_V1.into(),
            request_id: self.request_id,
            run_id: self.run_id,
            accepted: false,
            status: "refused".into(),
            error_code: Some(error_code.into()),
            capability: self.operation.clone().capability().into(),
            receipt_event_id: None,
            payload: serde_json::json!({"message": message}),
        }
    }
}

/// Canonicalize JSON objects recursively so request digests are stable across
/// transports that deserialize/re-serialize object keys in a different order.
fn canonical_json(value: &Value) -> Value {
    match value {
        Value::Object(object) => {
            let mut keys: Vec<_> = object.keys().collect();
            keys.sort();
            let mut canonical = Map::new();
            for key in keys {
                canonical.insert(key.clone(), canonical_json(&object[key]));
            }
            Value::Object(canonical)
        }
        Value::Array(items) => Value::Array(items.iter().map(canonical_json).collect()),
        other => other.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request() -> ControlRequest {
        let mut request = ControlRequest {
            schema: RUNTIME_CONTROL_SCHEMA_V1.into(),
            request_id: Uuid::new_v4(),
            run_id: Uuid::new_v4(),
            operation: ControlOperation::Interrupt,
            idempotency_key: "interrupt-1".into(),
            principal: ControlPrincipal {
                subject: "operator".into(),
                authority: "company_os".into(),
                capability: "run:interrupt".into(),
            },
            authentication: ControlAuthentication {
                scheme: "hmac-sha256".into(),
                key_id: "operator-key".into(),
                proof: "proof".into(),
                request_digest: None,
                issued_at_ms: 100,
                expires_at_ms: 200,
            },
            payload: serde_json::json!({}),
        };
        request.authentication.request_digest = Some(request.request_digest());
        request
    }

    #[test]
    fn controls_are_capability_bound_and_time_bounded() {
        let request = request();
        request.validate(150).unwrap();
        let mut contradictory = request.clone();
        contradictory.principal.capability = "run:model_change".into();
        assert!(contradictory.validate(150).is_err());
        assert!(
            !request
                .typed_refusal("unsupported_capability", "adapter refused")
                .accepted
        );
    }

    #[test]
    fn tool_detach_controls_require_a_call_id_and_the_detach_capability() {
        let mut detach = request();
        detach.operation = ControlOperation::DetachToolCall;
        detach.principal.capability = "run:tool_detach".into();
        detach.authentication.request_digest = Some(detach.request_digest());
        assert!(
            detach.validate(150).is_err(),
            "a detach without a call_id must fail at the protocol boundary"
        );

        detach.payload = serde_json::json!({"call_id": "call-1", "reason": "slow"});
        detach.authentication.request_digest = Some(detach.request_digest());
        detach.validate(150).unwrap();

        let mut undetach = detach.clone();
        undetach.operation = ControlOperation::UndetachToolCall;
        undetach.authentication.request_digest = Some(undetach.request_digest());
        undetach.validate(150).unwrap();

        let mut wrong_capability = detach.clone();
        wrong_capability.principal.capability = "run:interrupt".into();
        wrong_capability.authentication.request_digest = Some(wrong_capability.request_digest());
        assert!(wrong_capability.validate(150).is_err());

        let mut control_char = detach.clone();
        control_char.payload = serde_json::json!({"call_id": "call\u{7}1"});
        control_char.authentication.request_digest = Some(control_char.request_digest());
        assert!(control_char.validate(150).is_err());
    }

    #[test]
    fn request_digest_binds_payload_and_identity() {
        let request = request();
        let digest = request.request_digest();
        assert_eq!(
            request.authentication.request_digest.as_deref(),
            Some(digest.as_str())
        );
        let mut changed = request.clone();
        changed.payload = serde_json::json!({"different": true});
        assert!(changed.validate(150).is_err());
        changed.authentication.request_digest = Some(changed.request_digest());
        changed
            .validate(150)
            .expect("updated digest binds updated payload");
    }

    #[test]
    fn typed_projection_guards_reject_contradictory_operator_state() {
        let provenance = PermissionDecisionProvenance {
            schema: PERMISSION_PROVENANCE_SCHEMA_V1.into(),
            scope: "workspace:read".into(),
            source: "policy:default".into(),
            reason: "read-only tool".into(),
            expires_at_ms: Some(200),
            input_digest: "sha256:input".into(),
            classification: "temporary".into(),
        };
        provenance.validate().unwrap();
        let mut invalid = provenance.clone();
        invalid.classification = "forever".into();
        assert!(invalid.validate().is_err());

        let progress = TaskProgressProjection {
            schema: TASK_PROGRESS_SCHEMA_V1.into(),
            task_id: Uuid::new_v4(),
            run_id: Uuid::new_v4(),
            parent_run_id: None,
            status: "running".into(),
            completed_steps: 1,
            total_steps: Some(2),
            output_refs: vec!["receipt:1".into()],
            stop_state: None,
            dependency_notifications: Vec::new(),
        };
        progress.validate().unwrap();
        let mut contradictory = progress;
        contradictory.completed_steps = 3;
        assert!(contradictory.validate().is_err());
    }
}
