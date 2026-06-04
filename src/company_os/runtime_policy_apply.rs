//! Apply active RuntimePolicy JSON into worker/agent-chat prompt context.

use serde_json::Value;
use sqlx::PgPool;
use uuid::Uuid;

use super::runtime_policy_activation;

/// Extract behavioral instructions from an activated policy document.
pub fn format_policy_for_worker_context(policy: &Value) -> String {
    let mut out = String::new();

    if let Some(addendum) = policy
        .get("prompt_addendum")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
    {
        out.push_str("### Policy instructions\n\n");
        out.push_str(addendum.trim());
        out.push_str("\n\n");
    }

    if let Some(changes) = policy.get("changes").and_then(|v| v.as_array()) {
        if !changes.is_empty() {
            out.push_str("### Policy changes\n\n");
            for c in changes.iter().take(12) {
                if let Some(line) = c.as_str() {
                    out.push_str(&format!("- {line}\n"));
                } else if let (Some(k), Some(v)) = (c.get("key"), c.get("value")) {
                    out.push_str(&format!("- `{}`: {}\n", k, v));
                }
            }
            out.push('\n');
        }
    }

    if let Some(tools) = policy.get("tool_allowlist").and_then(|v| v.as_array()) {
        if !tools.is_empty() {
            out.push_str("### Allowed tools (policy)\n\n");
            for t in tools.iter().take(24) {
                if let Some(s) = t.as_str() {
                    out.push_str(&format!("- `{s}`\n"));
                }
            }
            out.push('\n');
        }
    }

    if let Some(k) = policy.get("memory_top_k").and_then(|v| v.as_u64()) {
        out.push_str(&format!(
            "### Memory retrieval (policy)\n\n- top_k: {k}\n\n"
        ));
    }

    if let Some(harness) = policy.get("hsm_runner_config") {
        if let Some(mem) = harness
            .get("memory_injection_enabled")
            .and_then(|v| v.as_bool())
        {
            out.push_str(&format!(
                "### Harness config (policy)\n\n- memory_injection_enabled: {mem}\n\n"
            ));
        }
    }

    out
}

/// Append active runtime policy metadata + applied policy body to worker context.
pub async fn append_active_policy_section(out: &mut String, pool: &PgPool, company_id: Uuid) {
    let Ok(Some((policy_meta, policy_doc))) =
        runtime_policy_activation::active_runtime_policy_document(pool, company_id).await
    else {
        return;
    };

    out.push_str("## Active RuntimePolicy\n\n");
    out.push_str(&format!(
        "- version: `{}`\n- title: {}\n- policy_version_id: `{}`\n",
        policy_meta.version, policy_meta.title, policy_meta.id
    ));
    if let Some(delta_id) = policy_meta.source_delta_id {
        out.push_str(&format!("- source_delta_id: `{delta_id}`\n"));
    }
    let applied = format_policy_for_worker_context(&policy_doc);
    if !applied.trim().is_empty() {
        out.push_str("\n");
        out.push_str(&applied);
    }
    out.push('\n');
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn formats_prompt_addendum() {
        let policy = json!({ "prompt_addendum": "Always cite sources." });
        let out = format_policy_for_worker_context(&policy);
        assert!(out.contains("Always cite sources."));
    }
}
