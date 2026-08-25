//! Apply active RuntimePolicy JSON into worker/agent-chat prompt context.

use serde_json::Value;
use sqlx::PgPool;
use std::collections::BTreeSet;
use uuid::Uuid;

use super::runtime_policy_activation;

const SUBAGENT_ROLES: [&str; 5] = ["scout", "researcher", "reviewer", "oracle", "worker"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SubagentCapabilityPolicy {
    pub enabled: bool,
    pub approval_required: bool,
    pub max_depth: i32,
    pub max_tree_spawns: i64,
    pub budget_monthly_cents: i32,
    pub allowed_roles: Vec<String>,
}

impl Default for SubagentCapabilityPolicy {
    fn default() -> Self {
        Self {
            enabled: false,
            approval_required: true,
            max_depth: 1,
            max_tree_spawns: 1,
            budget_monthly_cents: 0,
            allowed_roles: Vec::new(),
        }
    }
}

/// Parse the only RuntimePolicy section allowed to widen a run's subagent
/// ceiling. Missing policy stays disabled; malformed policy is an admission
/// error instead of silently falling back to ambient process configuration.
pub(crate) fn subagent_capability_from_policy(
    policy: &Value,
) -> Result<SubagentCapabilityPolicy, String> {
    let Some(raw) = policy.pointer("/run_capabilities/subagents") else {
        return Ok(SubagentCapabilityPolicy::default());
    };
    let object = raw
        .as_object()
        .ok_or_else(|| "subagent RuntimePolicy must be an object".to_owned())?;
    let enabled = object
        .get("enabled")
        .and_then(Value::as_bool)
        .ok_or_else(|| "subagent RuntimePolicy enabled must be a boolean".to_owned())?;
    let approval = object
        .get("approval")
        .and_then(Value::as_str)
        .unwrap_or("required");
    let approval_required = match approval {
        "required" => true,
        "policy" => false,
        _ => {
            return Err("subagent RuntimePolicy approval must be `required` or `policy`".to_owned())
        }
    };
    let max_depth = object.get("max_depth").and_then(Value::as_i64).unwrap_or(1);
    if !(1..=8).contains(&max_depth) {
        return Err("subagent RuntimePolicy max_depth must be between 1 and 8".to_owned());
    }
    let max_tree_spawns = object
        .get("max_tree_spawns")
        .and_then(Value::as_i64)
        .unwrap_or(1);
    if !(1..=64).contains(&max_tree_spawns) {
        return Err("subagent RuntimePolicy max_tree_spawns must be between 1 and 64".to_owned());
    }
    let budget_monthly_cents = object
        .get("budget_monthly_cents")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    if enabled && !(1..=100_000_000).contains(&budget_monthly_cents) {
        return Err(
            "enabled subagent RuntimePolicy budget_monthly_cents must be between 1 and 100000000"
                .to_owned(),
        );
    }
    let raw_roles = object
        .get("allowed_roles")
        .and_then(Value::as_array)
        .ok_or_else(|| "subagent RuntimePolicy allowed_roles must be an array".to_owned())?;
    let mut seen = BTreeSet::new();
    let mut allowed_roles = Vec::new();
    for raw_role in raw_roles {
        let role = raw_role
            .as_str()
            .ok_or_else(|| "subagent RuntimePolicy roles must be strings".to_owned())?;
        if !SUBAGENT_ROLES.contains(&role) {
            return Err(format!(
                "subagent RuntimePolicy role `{role}` is unsupported"
            ));
        }
        if seen.insert(role) {
            allowed_roles.push(role.to_owned());
        }
    }
    if enabled && allowed_roles.is_empty() {
        return Err("enabled subagent RuntimePolicy requires at least one role".to_owned());
    }
    Ok(SubagentCapabilityPolicy {
        enabled,
        approval_required,
        max_depth: max_depth as i32,
        max_tree_spawns,
        budget_monthly_cents: budget_monthly_cents as i32,
        allowed_roles,
    })
}

fn mapped_memory_injection_enabled(policy: &Value) -> Option<bool> {
    policy
        .get("memory_injection_enabled")
        .and_then(Value::as_bool)
        .or_else(|| {
            // Read-only compatibility for already-activated legacy rows. New
            // imports never write the opaque wrapper.
            policy
                .pointer("/hsm_runner_config/memory_injection_enabled")
                .and_then(Value::as_bool)
        })
}

/// Resolve the active policy's actual memory-context switch. `None` preserves
/// the historical default (memory enabled); an explicit false suppresses the
/// memory retrieval section in the live worker prompt assembler.
pub(crate) async fn active_memory_injection_enabled(
    pool: &PgPool,
    company_id: Uuid,
) -> Result<Option<bool>, sqlx::Error> {
    Ok(
        runtime_policy_activation::active_runtime_policy_document(pool, company_id)
            .await?
            .and_then(|(_, policy)| mapped_memory_injection_enabled(&policy)),
    )
}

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

    let memory_enabled = mapped_memory_injection_enabled(policy);
    if let Some(mem) = memory_enabled {
        out.push_str(&format!(
            "### Harness config (policy)\n\n- memory_injection_enabled: {mem}\n\n"
        ));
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
        out.push('\n');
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

    #[test]
    fn applies_only_explicitly_mapped_memory_policy() {
        let policy = json!({ "memory_injection_enabled": false });
        let out = format_policy_for_worker_context(&policy);
        assert!(out.contains("memory_injection_enabled: false"));
    }

    #[test]
    fn subagents_are_enabled_only_by_an_explicit_bounded_policy() {
        let absent = subagent_capability_from_policy(&json!({})).unwrap();
        assert!(!absent.enabled);
        assert!(absent.approval_required);

        let selected = subagent_capability_from_policy(&json!({
            "run_capabilities": {
                "subagents": {
                    "enabled": true,
                    "approval": "required",
                    "max_depth": 2,
                    "max_tree_spawns": 4,
                    "budget_monthly_cents": 2500,
                    "allowed_roles": ["scout", "reviewer", "worker"]
                }
            }
        }))
        .unwrap();
        assert!(selected.enabled);
        assert!(selected.approval_required);
        assert_eq!(selected.max_depth, 2);
        assert_eq!(selected.max_tree_spawns, 4);
        assert_eq!(selected.budget_monthly_cents, 2500);
        assert_eq!(selected.allowed_roles, vec!["scout", "reviewer", "worker"]);
    }

    #[test]
    fn malformed_subagent_policy_fails_closed() {
        let error = subagent_capability_from_policy(&json!({
            "run_capabilities": {
                "subagents": {
                    "enabled": true,
                    "approval": "never",
                    "max_depth": 99,
                    "max_tree_spawns": 0,
                    "allowed_roles": ["root"]
                }
            }
        }))
        .unwrap_err();

        assert!(error.contains("subagent RuntimePolicy"));
    }
}
