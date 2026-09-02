//! ECC-style tool firewall: optional exact allowlist + prefix blocklist (env-driven).

use std::collections::HashSet;

use hsm_agent_tools::{ToolPolicyDecision, ToolPolicyDisposition};

/// Permission context checked before every [`super::ToolRegistry::execute`].
#[derive(Clone, Debug)]
pub struct ToolPermissionContext {
    /// If non-empty, only these exact tool names may run.
    allow_exact: Option<HashSet<String>>,
    /// Tool names matching any of these prefixes (after trimming) are denied.
    block_prefixes: Vec<String>,
}

impl ToolPermissionContext {
    /// Read `HSM_TOOL_ALLOW` (comma-separated exact names) and `HSM_TOOL_BLOCK_PREFIXES` (comma-separated prefixes).
    /// When neither is set, all registered tools are allowed (subject only to blocks).
    pub fn from_env() -> Self {
        let allow_exact = std::env::var("HSM_TOOL_ALLOW").ok().and_then(|s| {
            let set: HashSet<String> = s
                .split(',')
                .map(|x| x.trim().to_string())
                .filter(|x| !x.is_empty())
                .collect();
            if set.is_empty() {
                None
            } else {
                Some(set)
            }
        });

        let block_prefixes = std::env::var("HSM_TOOL_BLOCK_PREFIXES")
            .ok()
            .map(|s| {
                s.split(',')
                    .map(|x| x.trim().to_string())
                    .filter(|x| !x.is_empty())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();

        Self {
            allow_exact,
            block_prefixes,
        }
    }

    /// No allowlist restriction, no blocks (tests and safe defaults).
    pub fn permissive() -> Self {
        Self {
            allow_exact: None,
            block_prefixes: Vec::new(),
        }
    }

    /// Allow only these exact tool names.
    pub fn allow_only(names: impl IntoIterator<Item = impl AsRef<str>>) -> Self {
        Self {
            allow_exact: Some(names.into_iter().map(|s| s.as_ref().to_string()).collect()),
            block_prefixes: Vec::new(),
        }
    }

    /// Deny tools whose names start with any of these prefixes (tests and programmatic setup).
    pub fn with_blocked_prefixes(prefixes: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self {
            allow_exact: None,
            block_prefixes: prefixes.into_iter().map(Into::into).collect(),
        }
    }

    /// Returns `Err(reason)` if the tool must not run.
    pub fn check(&self, tool_name: &str) -> Result<(), String> {
        let decision = self.decision(tool_name);
        if decision.disposition == ToolPolicyDisposition::Allow {
            Ok(())
        } else {
            Err(decision
                .decisive_evidence()
                .into_iter()
                .map(|evidence| evidence.detail.as_str())
                .collect::<Vec<_>>()
                .join("; "))
        }
    }

    /// Typed policy decision used by the canonical registry firewall.
    #[must_use]
    pub fn decision(&self, tool_name: &str) -> ToolPolicyDecision {
        let allowlist = match &self.allow_exact {
            Some(allowed) if allowed.contains(tool_name) => ToolPolicyDecision::allow(
                "tool_permissions.allow_exact",
                "allowlist_match",
                format!("tool '{tool_name}' is in the exact allowlist"),
            ),
            Some(_) => ToolPolicyDecision::deny(
                "tool_permissions.allow_exact",
                "not_in_allowlist",
                format!("not in HSM_TOOL_ALLOW allowlist (got '{tool_name}')"),
            ),
            None => ToolPolicyDecision::allow(
                "tool_permissions.allow_exact",
                "allowlist_not_configured",
                "no exact tool allowlist is configured",
            ),
        };
        let prefix = self
            .block_prefixes
            .iter()
            .find(|prefix| tool_name.starts_with(prefix.as_str()))
            .map_or_else(
                || {
                    ToolPolicyDecision::allow(
                        "tool_permissions.block_prefixes",
                        "prefix_not_blocked",
                        format!("tool '{tool_name}' matches no blocked prefix"),
                    )
                },
                |prefix| {
                    ToolPolicyDecision::deny(
                        "tool_permissions.block_prefixes",
                        "blocked_prefix",
                        format!("blocked by prefix '{prefix}' (HSM_TOOL_BLOCK_PREFIXES)"),
                    )
                },
            );
        ToolPolicyDecision::compose([allowlist, prefix])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allowlist_blocks_unknown() {
        let ctx = ToolPermissionContext::allow_only(["read_file", "grep"]);
        assert!(ctx.check("read_file").is_ok());
        assert!(ctx.check("bash").is_err());
    }

    #[test]
    fn block_prefix() {
        let ctx = ToolPermissionContext::with_blocked_prefixes(["git_", "bash"]);
        assert!(ctx.check("read_file").is_ok());
        assert!(ctx.check("git_push").is_err());
        assert!(ctx.check("bash").is_err());
    }

    #[test]
    fn typed_decision_reports_exact_allowlist_and_prefix_evidence() {
        let allowed = ToolPermissionContext::allow_only(["read_file"]).decision("read_file");
        assert_eq!(
            allowed.disposition,
            hsm_agent_tools::ToolPolicyDisposition::Allow
        );
        assert_eq!(allowed.evidence[0].reason_code, "allowlist_match");

        let denied = ToolPermissionContext::with_blocked_prefixes(["git_"]).decision("git_push");
        assert_eq!(
            denied.disposition,
            hsm_agent_tools::ToolPolicyDisposition::Deny
        );
        // `decision` composes [allowlist, prefix] in that fixed order, so with no
        // allowlist configured the deny evidence is the second entry. Pin both
        // so the ordering this test is named for is asserted, not assumed.
        assert_eq!(denied.evidence[0].reason_code, "allowlist_not_configured");
        assert_eq!(denied.evidence[1].reason_code, "blocked_prefix");
    }
}
