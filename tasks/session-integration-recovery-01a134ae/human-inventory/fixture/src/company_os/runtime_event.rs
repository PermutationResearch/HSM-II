//! Versioned provider-neutral runtime events.
//!
//! `runtime_control::CompletionEvent` remains the compatibility projection used
//! by existing broadcast consumers.  New harnesses may emit this richer
//! envelope and let the Company OS receipt stream remain the durable source of
//! truth.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use super::host_model_binding::HostModelBinding;

pub const RUNTIME_EVENT_SCHEMA_V2: &str = "hsm.company_os.runtime_event.v2";

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub struct RuntimeUsage {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_tokens: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completion_tokens: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_tokens: Option<i64>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct RuntimeEventV2 {
    pub schema: String,
    pub event_id: Uuid,
    pub run_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempt_id: Option<Uuid>,
    pub sequence: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_event_id: Option<Uuid>,
    pub ts_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    /// Effective model for this event.  Keep this as a first-class field even
    /// when a binding is present so lightweight consumers do not need to
    /// deserialize the full authority snapshot just to group usage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Requested/effective/source fields are repeated at the envelope level
    /// for stream consumers that do not deserialize the nested binding.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effective_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback_reason: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "host_model_binding",
        alias = "model_binding"
    )]
    pub model_binding: Option<HostModelBinding>,
    pub event_kind: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<RuntimeUsage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compaction: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requires_action: Option<Value>,
    /// Hook execution/approval facts are provider-neutral and may be absent
    /// when a harness has no hooks configured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hooks: Option<Value>,
    /// Durable task/subagent progress and parent/child lineage projection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_progress: Option<Value>,
    /// Context accounting snapshot (window, reserved output, compaction).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<Value>,
    /// Permission preview/decision provenance, if this event is gated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission: Option<Value>,
    /// MCP connector lifecycle facts, if this event concerns a connector.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp: Option<Value>,
    pub payload: Value,
}

impl RuntimeEventV2 {
    /// Lift the legacy broadcast projection into the durable, provider-neutral
    /// envelope.  The legacy event does not carry a run identity or sequence,
    /// so those are explicit inputs rather than guessed from a task key.
    /// Keeping this adapter here lets existing harnesses migrate incrementally
    /// while making the v2 wire shape canonical for new receipts.
    pub fn from_completion(
        event: &crate::runtime_control::CompletionEvent,
        run_id: Uuid,
        sequence: i64,
    ) -> Self {
        // CompletionEvent is the compatibility projection and some legacy
        // producers omit the binding even though they execute inside the
        // model-gateway scope. Recover the immutable scope here as a second
        // defence so a rich event cannot be downgraded merely because it was
        // lifted directly instead of passing through publish_completion.
        let binding = event
            .host_model_binding
            .clone()
            .or_else(crate::company_os::model_gateway::active_host_model_binding);
        let provider = event
            .provider
            .clone()
            .or_else(|| binding.as_ref().map(|value| value.provider.clone()));
        let model = event
            .effective_model
            .clone()
            .or_else(|| event.model.clone())
            .or_else(|| binding.as_ref().map(|value| value.effective_model.clone()));
        let payload = json!({
            "message": event.message,
            "task_key": event.task_key,
            "tool_name": event.tool_name,
            "call_id": event.call_id,
            "input": event.input,
            "stream_event": event.stream_event,
            "output_len": event.output_len,
            "structured_data": event.structured_data,
        });
        Self {
            schema: RUNTIME_EVENT_SCHEMA_V2.into(),
            event_id: Uuid::new_v4(),
            run_id,
            task_id: None,
            attempt_id: None,
            sequence,
            parent_event_id: None,
            ts_ms: event.ts_ms,
            provider,
            model,
            requested_model: binding
                .as_ref()
                .and_then(|value| value.requested_model.clone()),
            effective_model: binding.as_ref().map(|value| value.effective_model.clone()),
            model_source: binding.as_ref().map(|value| value.source.clone()),
            fallback_reason: binding
                .as_ref()
                .and_then(|value| value.fallback_reason.clone()),
            model_binding: binding,
            event_kind: event.event_type.clone(),
            status: if event.success { "ok" } else { "error" }.into(),
            usage: event.usage.clone(),
            cost_usd: event.cost_usd,
            retry: event.retry.clone(),
            compaction: event.compaction.clone(),
            requires_action: event.requires_action.clone(),
            hooks: event.hooks.clone(),
            task_progress: event.task_progress.clone(),
            context: event.context.clone(),
            permission: event.permission.clone(),
            mcp: event.mcp.clone(),
            payload,
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.schema != RUNTIME_EVENT_SCHEMA_V2 {
            return Err("runtime event schema is unsupported".into());
        }
        if self.event_id.is_nil() || self.run_id.is_nil() {
            return Err("runtime event identities must be non-nil".into());
        }
        if self.sequence < 0 {
            return Err("runtime event sequence must be non-negative".into());
        }
        if self.ts_ms < 0 {
            return Err("runtime event timestamp must be non-negative".into());
        }
        if self
            .parent_event_id
            .is_some_and(|event_id| event_id.is_nil())
        {
            return Err("runtime event parent_event_id must be non-nil when present".into());
        }
        if self.parent_event_id == Some(self.event_id) {
            return Err("runtime event cannot parent itself".into());
        }
        if serde_json::to_vec(&self.payload)
            .map(|bytes| bytes.len() > 256 * 1024)
            .unwrap_or(true)
        {
            return Err("runtime event payload is too large".into());
        }
        if self.event_kind.trim().is_empty() || self.event_kind.len() > 128 {
            return Err("runtime event kind is missing or too long".into());
        }
        if self.status.trim().is_empty() || self.status.len() > 64 {
            return Err("runtime event status is missing or too long".into());
        }
        // v2 is the durable per-turn contract, so every event — including a
        // tool-only or lifecycle event with no usage — carries the exact
        // immutable run authority.  Model-free legacy events remain supported
        // only through the v1 compatibility append route.
        let Some(binding) = self.model_binding.as_ref() else {
            return Err("runtime_event.v2 requires an immutable host_model_binding".into());
        };
        {
            binding.validate_for_event()?;
            if self
                .provider
                .as_deref()
                .is_some_and(|provider| provider != binding.provider)
            {
                return Err("runtime event provider contradicts host model binding".into());
            }
            if self
                .model
                .as_deref()
                .is_some_and(|model| model != binding.effective_model)
            {
                return Err("runtime event model contradicts host model binding".into());
            }
            if self
                .effective_model
                .as_deref()
                .is_some_and(|model| model != binding.effective_model)
            {
                return Err("runtime event effective_model contradicts host model binding".into());
            }
            if self
                .requested_model
                .as_deref()
                .is_some_and(|model| Some(model) != binding.requested_model.as_deref())
            {
                return Err("runtime event requested_model contradicts host model binding".into());
            }
            if self
                .model_source
                .as_deref()
                .is_some_and(|source| source != binding.source)
            {
                return Err("runtime event model_source contradicts host model binding".into());
            }
            if self
                .fallback_reason
                .as_deref()
                .is_some_and(|reason| Some(reason) != binding.fallback_reason.as_deref())
            {
                return Err("runtime event fallback_reason contradicts host model binding".into());
            }
        }
        if self
            .model
            .as_deref()
            .is_some_and(|model| model.trim().is_empty())
        {
            return Err("runtime event model cannot be blank".into());
        }
        if self
            .cost_usd
            .is_some_and(|cost| !cost.is_finite() || cost < 0.0)
        {
            return Err("runtime event cost must be finite and non-negative".into());
        }
        if self
            .usage
            .as_ref()
            .and_then(|usage| usage.total_tokens)
            .is_some_and(|total| total < 0)
        {
            return Err("runtime event total token usage must be non-negative".into());
        }
        if let Some(usage) = self.usage.as_ref() {
            for (label, value) in [
                ("prompt", usage.prompt_tokens),
                ("completion", usage.completion_tokens),
            ] {
                if value.is_some_and(|tokens| tokens < 0) {
                    return Err(format!(
                        "runtime event {label} token usage must be non-negative"
                    ));
                }
            }
            if let (Some(prompt), Some(completion), Some(total)) = (
                usage.prompt_tokens,
                usage.completion_tokens,
                usage.total_tokens,
            ) {
                if prompt.saturating_add(completion) > total {
                    return Err(
                        "runtime event total token usage is smaller than prompt + completion"
                            .into(),
                    );
                }
            }
        }
        validate_rich_projection("retry", self.retry.as_ref())?;
        validate_rich_projection("compaction", self.compaction.as_ref())?;
        validate_rich_projection("hooks", self.hooks.as_ref())?;
        validate_rich_projection("requires_action", self.requires_action.as_ref())?;
        // Rich fields are deliberately provider-neutral on the wire, but a
        // producer may not smuggle an untyped or contradictory projection
        // into the durable event stream.  Keep the fields as JSON for
        // forward-compatible additions while validating every v1 contract
        // that Company OS already owns.
        if let Some(value) = self.context.as_ref() {
            let inspection: super::runtime_control_protocol::ContextInspection =
                serde_json::from_value(value.clone())
                    .map_err(|error| format!("runtime event context is invalid: {error}"))?;
            inspection.validate()?;
            if inspection.run_id != self.run_id {
                return Err("runtime event context run_id contradicts event run_id".into());
            }
        }
        if let Some(value) = self.permission.as_ref() {
            let schema = value.get("schema").and_then(Value::as_str).ok_or_else(|| {
                "runtime event permission projection requires a schema".to_string()
            })?;
            if schema == super::runtime_control_protocol::PERMISSION_PREVIEW_SCHEMA_V1 {
                let preview: super::runtime_control_protocol::PermissionPreview =
                    serde_json::from_value(value.clone()).map_err(|error| {
                        format!("runtime event permission preview is invalid: {error}")
                    })?;
                preview.validate()?;
                if preview.run_id != self.run_id {
                    return Err(
                        "runtime event permission preview run_id contradicts event run_id".into(),
                    );
                }
            } else if schema == super::runtime_control_protocol::PERMISSION_PROVENANCE_SCHEMA_V1 {
                let provenance: super::runtime_control_protocol::PermissionDecisionProvenance =
                    serde_json::from_value(value.clone()).map_err(|error| {
                        format!("runtime event permission provenance is invalid: {error}")
                    })?;
                provenance.validate()?;
            } else {
                return Err("runtime event permission schema is unsupported".into());
            }
        }
        if let Some(value) = self.mcp.as_ref() {
            let projection: super::runtime_control_protocol::McpLifecycleProjection =
                serde_json::from_value(value.clone())
                    .map_err(|error| format!("runtime event MCP projection is invalid: {error}"))?;
            projection.validate()?;
        }
        if let Some(value) = self.task_progress.as_ref() {
            let progress: super::runtime_control_protocol::TaskProgressProjection =
                serde_json::from_value(value.clone())
                    .map_err(|error| format!("runtime event task progress is invalid: {error}"))?;
            progress.validate()?;
            if progress.run_id != self.run_id {
                return Err("runtime event task progress run_id contradicts event run_id".into());
            }
            if self
                .task_id
                .is_some_and(|task_id| task_id != progress.task_id)
            {
                return Err("runtime event task progress task_id contradicts event task_id".into());
            }
        }
        Ok(())
    }
}

/// Rich runtime fields remain extensible JSON so provider adapters can add
/// bounded keys without a schema migration, but they are still typed at the
/// envelope boundary: every projection is an object and any numeric counters
/// that the common contract names are non-negative.  This prevents a scalar,
/// raw transcript, or contradictory negative accounting value from being
/// mistaken for a valid v2 event.
fn validate_rich_projection(name: &str, value: Option<&Value>) -> Result<(), String> {
    let Some(value) = value else {
        return Ok(());
    };
    let Some(object) = value.as_object() else {
        return Err(format!("runtime event {name} projection must be an object"));
    };
    if serde_json::to_vec(value)
        .map(|bytes| bytes.len() > 64 * 1024)
        .unwrap_or(true)
    {
        return Err(format!("runtime event {name} projection is too large"));
    }
    for key in [
        "attempt",
        "max_attempts",
        "delay_ms",
        "kept_messages",
        "dropped_messages",
        "summary_tokens",
    ] {
        if let Some(number) = object.get(key) {
            let valid =
                number.as_i64().is_some_and(|value| value >= 0) || number.as_u64().is_some();
            if !valid {
                return Err(format!(
                    "runtime event {name} field {key} must be a non-negative integer"
                ));
            }
        }
    }
    if let Some(schema) = object.get("schema") {
        if !schema
            .as_str()
            .is_some_and(|value| !value.trim().is_empty() && value.len() <= 128)
        {
            return Err(format!("runtime event {name} schema is invalid"));
        }
    }
    if name == "requires_action" {
        for key in ["kind", "status", "payload_digest"] {
            if object
                .get(key)
                .is_some_and(|value| value.as_str().is_none_or(|text| text.trim().is_empty()))
            {
                return Err(format!(
                    "runtime event requires_action field {key} must be a non-empty string"
                ));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rich_event_is_versioned_and_validates() {
        let run_id = Uuid::new_v4();
        let binding = HostModelBinding {
            schema: super::super::host_model_binding::HOST_MODEL_BINDING_SCHEMA_V1.into(),
            provider: "claude".into(),
            model: "claude-opus-5".into(),
            source: super::super::host_model_binding::SOURCE_CLAUDE_HOST.into(),
            attestation: super::super::host_model_binding::HostModelAttestation {
                authority: "claude".into(),
                reference: "sha256:rich-event".into(),
            },
            fallback_policy: "deny".into(),
            fallback_reason: None,
            requested_model: Some("claude-opus-5".into()),
            effective_model: "claude-opus-5".into(),
        };
        let event = RuntimeEventV2 {
            schema: RUNTIME_EVENT_SCHEMA_V2.into(),
            event_id: Uuid::new_v4(),
            run_id,
            task_id: None,
            attempt_id: None,
            sequence: 1,
            parent_event_id: None,
            ts_ms: 1,
            provider: Some("claude".into()),
            model: Some("claude-opus-5".into()),
            requested_model: Some("claude-opus-5".into()),
            effective_model: Some("claude-opus-5".into()),
            model_source: Some(super::super::host_model_binding::SOURCE_CLAUDE_HOST.into()),
            fallback_reason: None,
            model_binding: Some(binding),
            event_kind: "usage".into(),
            status: "ok".into(),
            usage: Some(RuntimeUsage {
                prompt_tokens: Some(3),
                completion_tokens: Some(5),
                total_tokens: Some(8),
            }),
            cost_usd: Some(0.01),
            retry: None,
            compaction: None,
            requires_action: None,
            hooks: None,
            task_progress: None,
            context: None,
            permission: None,
            mcp: None,
            payload: serde_json::json!({"source":"provider"}),
        };
        event.validate().unwrap();
        assert_eq!(
            serde_json::to_value(event).unwrap()["schema"],
            RUNTIME_EVENT_SCHEMA_V2
        );
    }

    #[test]
    fn legacy_completion_lifts_to_canonical_host_model_wire_name() {
        let binding = HostModelBinding {
            schema: super::super::host_model_binding::HOST_MODEL_BINDING_SCHEMA_V1.into(),
            provider: "claude".into(),
            model: "claude-opus-5".into(),
            source: super::super::host_model_binding::SOURCE_CLAUDE_HOST.into(),
            attestation: super::super::host_model_binding::HostModelAttestation {
                authority: "claude".into(),
                reference: "sha256:claude".into(),
            },
            fallback_policy: "deny".into(),
            fallback_reason: None,
            requested_model: Some("claude-opus-5".into()),
            effective_model: "claude-opus-5".into(),
        };
        let mut completion = crate::runtime_control::CompletionEvent::background_completion(
            "run-1",
            true,
            "done".into(),
        );
        completion.host_model_binding = Some(binding.clone());
        completion.provider = Some(binding.provider.clone());
        completion.model = Some(binding.effective_model.clone());
        let rich = RuntimeEventV2::from_completion(&completion, Uuid::new_v4(), 7);
        rich.validate().unwrap();
        let encoded = serde_json::to_value(rich).unwrap();
        assert!(encoded.get("host_model_binding").is_some());
        assert!(encoded.get("model_binding").is_none());
        assert_eq!(encoded["sequence"], 7);
    }

    #[test]
    fn rich_projection_fields_are_typed_and_bounded() {
        let run_id = Uuid::new_v4();
        let binding = HostModelBinding::host_selected(
            super::super::host_model_binding::SOURCE_CLAUDE_HOST,
            "claude",
            "claude-opus-5",
            "sha256:rich-projection",
        )
        .unwrap();
        let mut event = RuntimeEventV2 {
            schema: RUNTIME_EVENT_SCHEMA_V2.into(),
            event_id: Uuid::new_v4(),
            run_id,
            task_id: None,
            attempt_id: None,
            sequence: 1,
            parent_event_id: None,
            ts_ms: 1,
            provider: Some("claude".into()),
            model: Some("claude-opus-5".into()),
            requested_model: Some("claude-opus-5".into()),
            effective_model: Some("claude-opus-5".into()),
            model_source: Some(super::super::host_model_binding::SOURCE_CLAUDE_HOST.into()),
            fallback_reason: None,
            model_binding: Some(binding),
            event_kind: "turn".into(),
            status: "ok".into(),
            usage: None,
            cost_usd: None,
            retry: Some(json!({"attempt": 2, "delay_ms": 10})),
            compaction: Some(json!({"state": "compacted", "summary_tokens": 8})),
            requires_action: Some(json!({
                "schema": "hsm.company_os.requires_action_projection.v1",
                "kind": "permission",
                "status": "waiting",
                "payload_digest": "sha256:action"
            })),
            hooks: Some(json!({"digest": "sha256:hook"})),
            task_progress: None,
            context: None,
            permission: None,
            mcp: None,
            payload: json!({"digest":"sha256:payload"}),
        };
        event.validate().unwrap();
        event.retry = Some(json!("raw provider transcript"));
        assert!(event.validate().is_err());
        event.retry = Some(json!({"attempt": -1}));
        assert!(event.validate().is_err());
    }

    #[test]
    fn model_aware_runtime_events_require_host_model_authority() {
        let event = RuntimeEventV2 {
            schema: RUNTIME_EVENT_SCHEMA_V2.into(),
            event_id: Uuid::new_v4(),
            run_id: Uuid::new_v4(),
            task_id: None,
            attempt_id: None,
            sequence: 0,
            parent_event_id: None,
            ts_ms: 1,
            provider: Some("ollama".into()),
            model: Some("qwen2.5:1.5b".into()),
            requested_model: None,
            effective_model: None,
            model_source: None,
            fallback_reason: None,
            model_binding: None,
            event_kind: "usage".into(),
            status: "ok".into(),
            usage: Some(RuntimeUsage {
                prompt_tokens: Some(1),
                completion_tokens: Some(1),
                total_tokens: Some(2),
            }),
            cost_usd: Some(0.0),
            retry: None,
            compaction: None,
            requires_action: None,
            hooks: None,
            task_progress: None,
            context: None,
            permission: None,
            mcp: None,
            payload: json!({}),
        };
        assert!(event.validate().is_err());
    }

    #[test]
    fn every_v2_turn_requires_binding_even_without_model_usage() {
        let event = RuntimeEventV2 {
            schema: RUNTIME_EVENT_SCHEMA_V2.into(),
            event_id: Uuid::new_v4(),
            run_id: Uuid::new_v4(),
            task_id: None,
            attempt_id: None,
            sequence: 0,
            parent_event_id: None,
            ts_ms: 1,
            provider: None,
            model: None,
            requested_model: None,
            effective_model: None,
            model_source: None,
            fallback_reason: None,
            model_binding: None,
            event_kind: "tool_start".into(),
            status: "ok".into(),
            usage: None,
            cost_usd: None,
            retry: None,
            compaction: None,
            requires_action: None,
            hooks: None,
            task_progress: None,
            context: None,
            permission: None,
            mcp: None,
            payload: json!({"tool_name":"read"}),
        };
        assert_eq!(
            event.validate().unwrap_err(),
            "runtime_event.v2 requires an immutable host_model_binding"
        );
    }
}
