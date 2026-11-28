use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use uuid::Uuid;

fn id(value: &Value, key: &str) -> Option<Uuid> {
    let text = value.get(key)?.as_str()?;
    let id = Uuid::parse_str(text).ok()?;
    (!id.is_nil() && id.to_string() == text).then_some(id)
}

/// Project only closed identities and reason codes, never raw tool data or paths.
pub(super) fn diagnostic_event(
    event_id: Uuid,
    task_id: Uuid,
    kind: &str,
    payload: &Value,
    created_at: DateTime<Utc>,
) -> Option<Value> {
    let (decision, reason) = match kind {
        "dispatch_refused" => {
            let reason = payload.get("reason")?.as_str()?;
            if !reason.starts_with("workspace_baseline_")
                || reason.len() > 100
                || !reason
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte == b'_')
            {
                return None;
            }
            ("denied", Some(reason))
        }
        "workspace_baseline_admitted"
        | "workspace_baseline_tool_start"
        | "workspace_baseline_tool_complete"
        | "workspace_baseline_terminal" => {
            let failed = payload.get("success").and_then(Value::as_bool) == Some(false)
                || payload.get("status").and_then(Value::as_str) == Some("error");
            (if failed { "error" } else { "observed" }, None)
        }
        _ => return None,
    };
    Some(json!({
        "eventId":event_id,"source":"server_diagnostic","kind":kind,
        "decision":decision,"reasonCode":reason,"observedAt":created_at,
        "taskId":task_id,"runId":id(payload,"run_id"),"callId":id(payload,"call_id"),
        "dispatchGeneration":id(payload,"dispatch_generation"),
    }))
}
