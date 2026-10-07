//! Apply active RuntimePolicy JSON into worker/agent-chat prompt context.

use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use std::collections::BTreeSet;
use std::fmt;
use uuid::Uuid;

use super::runtime_policy_activation;

pub const LIVE_RUNTIME_POLICY_PROMPT_MAX_BYTES: usize = 64 * 1024;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AppliedRuntimePolicyPrompt {
    pub rendered: String,
    pub receipt: super::prompt_receipts::EffectivePromptReceipt,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RuntimePolicyPromptApplyError {
    Compile(super::governed_prompt::RuntimePolicyPromptCompileError),
    Receipt(super::prompt_receipts::PromptReceiptError),
}

impl fmt::Display for RuntimePolicyPromptApplyError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Compile(error) => {
                write!(formatter, "governed prompt compilation failed: {error:?}")
            }
            Self::Receipt(error) => write!(formatter, "effective prompt receipt failed: {error}"),
        }
    }
}

impl std::error::Error for RuntimePolicyPromptApplyError {}

/// Apply the typed prompt program from one already-selected RuntimePolicy to a
/// live caller-owned Constitution. The caller supplies the final pre-policy
/// bytes (after any surface-specific context controller), and receives the
/// exact rendered bytes and compiler-authored receipt.
pub fn apply_runtime_policy_prompt_to_constitution(
    policy: Option<&Value>,
    surface: &str,
    protected_constitution: &str,
    max_bytes: usize,
) -> Result<AppliedRuntimePolicyPrompt, RuntimePolicyPromptApplyError> {
    if let Some(policy) = policy {
        let constitution_version = format!(
            "protected-{:x}",
            Sha256::digest(protected_constitution.as_bytes())
        );
        let constitution = super::governed_prompt::PromptLayer {
            kind: super::governed_prompt::PromptLayerKind::Constitution,
            version: constitution_version,
            content: protected_constitution.to_owned(),
        };
        if let Some(compiled) = super::governed_prompt::compile_runtime_policy_prompt_program(
            surface,
            max_bytes,
            constitution,
            policy,
        )
        .map_err(RuntimePolicyPromptApplyError::Compile)?
        {
            return Ok(AppliedRuntimePolicyPrompt {
                rendered: compiled.rendered,
                receipt: compiled.receipt,
            });
        }
    }

    let receipt = super::prompt_receipts::EffectivePromptReceipt::new(
        surface,
        protected_constitution.as_bytes(),
        &[],
    )
    .map_err(RuntimePolicyPromptApplyError::Receipt)?;
    Ok(AppliedRuntimePolicyPrompt {
        rendered: protected_constitution.to_owned(),
        receipt,
    })
}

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

/// A present-but-wrong-typed integer field is a malformed-policy admission
/// error, not a silent fall-back to the field's default; only an absent key
/// takes the default. This keeps every optional integer field in
/// `subagent_capability_from_policy` as fail-closed as the mandatory ones.
fn optional_i64_field(
    object: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<i64>, String> {
    match object.get(key) {
        None => Ok(None),
        Some(value) => value
            .as_i64()
            .map(Some)
            .ok_or_else(|| format!("subagent RuntimePolicy {key} must be an integer")),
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
            return Err(
                "subagent RuntimePolicy approval must be `required` or `policy`".to_owned(),
            );
        }
    };
    let max_depth = optional_i64_field(object, "max_depth")?.unwrap_or(1);
    if !(1..=8).contains(&max_depth) {
        return Err("subagent RuntimePolicy max_depth must be between 1 and 8".to_owned());
    }
    let max_tree_spawns = optional_i64_field(object, "max_tree_spawns")?.unwrap_or(1);
    if !(1..=64).contains(&max_tree_spawns) {
        return Err("subagent RuntimePolicy max_tree_spawns must be between 1 and 64".to_owned());
    }
    let budget_monthly_cents = optional_i64_field(object, "budget_monthly_cents")?.unwrap_or(0);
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

    match super::governed_prompt::prompt_layers_from_runtime_policy(policy) {
        Ok(layers) if !layers.is_empty() => {
            // The live prompt compiler applies these layers after the caller's
            // protected Constitution. Repeating their bodies in this context
            // prefix would bypass precedence, budgeting, and receipt binding.
            out.push_str("### Governed prompt program\n\n- applied by the canonical live prompt compiler\n\n");
        }
        Ok(_) => {
            // Read-only compatibility for active policy rows created before
            // the typed prompt-program contract. New prompt changes should use
            // prompt_program so scope, version, and precedence are explicit.
            if let Some(addendum) = policy
                .get("prompt_addendum")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
            {
                out.push_str("### Policy instructions (legacy)\n\n");
                out.push_str(addendum.trim());
                out.push_str("\n\n");
            }
        }
        Err(_) => {
            // Active malformed prompt data is withheld rather than falling
            // back to another instruction source and silently changing
            // behavior. The safe marker is observable without echoing content.
            out.push_str("### Governed prompt program\n\n- invalid prompt program withheld\n\n");
        }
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
    fn formats_typed_prompt_program_in_governed_precedence_order() {
        let policy = json!({
            "prompt_program": {
                "schema": super::super::governed_prompt::PROMPT_PROGRAM_SCHEMA,
                "layers": [
                    {"kind":"task", "version":"task-v1", "content":"Return a bounded artifact."},
                    {"kind":"company", "version":"company-v2", "content":"Cite company evidence."}
                ]
            }
        });
        let out = format_policy_for_worker_context(&policy);
        assert!(!out.contains("Cite company evidence."));
        assert!(!out.contains("Return a bounded artifact."));

        let applied = apply_runtime_policy_prompt_to_constitution(
            Some(&policy),
            "native_worker",
            "CORE",
            4096,
        )
        .expect("live canonical compiler should apply the typed program");
        assert_eq!(
            applied.rendered,
            "CORE\n\nCite company evidence.\n\nReturn a bounded artifact."
        );
        assert_eq!(applied.receipt.file_component_count, 3);
        applied
            .receipt
            .validate_bound_prompt("native_worker", applied.rendered.as_bytes())
            .expect("receipt must bind the exact rendered bytes");
    }

    #[test]
    fn malformed_typed_program_never_falls_back_to_legacy_prompt_text() {
        let policy = json!({
            "prompt_addendum": "LEGACY MUST NOT RUN",
            "prompt_program": {"schema": "wrong", "layers": []}
        });

        assert!(apply_runtime_policy_prompt_to_constitution(
            Some(&policy),
            "agent_chat",
            "CORE",
            4096,
        )
        .is_err());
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
