//! Phase 0 — long-horizon gateway contract types (JSON-serde friendly).

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Identifies a conversation / run thread for the long-horizon harness.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct RunIdentity {
    pub thread_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_run_id: Option<String>,
    /// One id for billing / tracing across coordinator steps and tool checkpoints (layer 12).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub correlation_id: Option<String>,
}

/// Who is acting in this step (lead orchestrator vs delegated sub-agent).
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum LhActorRole {
    #[default]
    Lead,
    Subagent,
}

/// How this actor may see or mutate shared harness state.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum LhContextScope {
    /// Sub-agent sees only its own context blob; stricter tool policy applies.
    #[default]
    Isolated,
    SharedRead,
    SharedWrite,
}

/// Reference to an artifact produced or consumed by the harness (path, URL, or opaque id).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct LhArtifactRef {
    pub uri: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
}

/// Uploaded or staged input (companion to artifacts).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct LhUploadRef {
    pub uri: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime: Option<String>,
}

/// Boundary-verified principal metadata carried through one harness turn.
///
/// This is deliberately a reference, not a bearer credential: the token value
/// is never placed on the envelope, in tool parameters, or in receipts.  A
/// worker may construct this value only after authenticating at its transport
/// boundary; sub-agent envelopes can then attenuate the already-verified scope
/// set without gaining new authority.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct PrincipalRef {
    pub principal: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_id: Option<String>,
    #[serde(default)]
    pub scopes: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_behalf_of: Option<String>,
}

impl PrincipalRef {
    /// Construct a reference after the caller token has been verified.  The
    /// token itself is intentionally not accepted by this API.
    pub fn verified(
        principal: impl Into<String>,
        token_id: Option<impl Into<String>>,
        scopes: impl IntoIterator<Item = impl Into<String>>,
        on_behalf_of: Option<impl Into<String>>,
    ) -> Self {
        Self {
            principal: principal.into(),
            token_id: token_id.map(Into::into),
            scopes: scopes.into_iter().map(Into::into).collect(),
            on_behalf_of: on_behalf_of.map(Into::into),
        }
    }

    /// Return a child reference containing only scopes explicitly allowed by
    /// the parent.  Scope order is retained for deterministic receipts.
    pub fn attenuate(&self, allowed_scopes: impl IntoIterator<Item = impl AsRef<str>>) -> Self {
        let allowed: std::collections::HashSet<String> = allowed_scopes
            .into_iter()
            .map(|scope| scope.as_ref().to_string())
            .collect();
        Self {
            principal: self.principal.clone(),
            token_id: self.token_id.clone(),
            scopes: self
                .scopes
                .iter()
                .filter(|scope| allowed.contains(scope.as_str()))
                .cloned()
                .collect(),
            on_behalf_of: self.on_behalf_of.clone(),
        }
    }
}

/// One tool invocation with optional provenance for auditing / tracing.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct LhToolInvocationEnvelope {
    pub tool_name: String,
    pub parameters: Value,
    pub call_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provenance: Option<String>,
}

/// Per-turn harness envelope: attach to HTTP/gateway requests or set on [`crate::tools::ToolRegistry`].
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct HarnessRunEnvelope {
    pub run: RunIdentity,
    #[serde(default)]
    pub actor: LhActorRole,
    #[serde(default)]
    pub context_scope: LhContextScope,
    #[serde(default)]
    pub artifacts: Vec<LhArtifactRef>,
    #[serde(default)]
    pub uploads: Vec<LhUploadRef>,
    /// Principal authenticated for this turn, if the transport supplied one.
    /// Older envelopes remain valid when this is absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub principal: Option<PrincipalRef>,
}

impl HarnessRunEnvelope {
    pub fn lead_thread(thread_id: impl Into<String>) -> Self {
        Self {
            run: RunIdentity {
                thread_id: thread_id.into(),
                turn_id: None,
                parent_run_id: None,
                correlation_id: None,
            },
            actor: LhActorRole::Lead,
            context_scope: LhContextScope::SharedWrite,
            artifacts: Vec::new(),
            uploads: Vec::new(),
            principal: None,
        }
    }

    /// Isolated subagent run linked to `parent.run.thread_id` (coordinator / layer-12 handoff).
    pub fn subagent_delegate(parent: &HarnessRunEnvelope, sub_slug: impl Into<String>) -> Self {
        Self::subagent_delegate_with_principal(parent, sub_slug, parent.principal.clone())
    }

    /// Build a child envelope with a caller-supplied attenuated principal.
    /// Passing `None` is the safe choice for an untrusted/anonymous child.
    pub fn subagent_delegate_with_principal(
        parent: &HarnessRunEnvelope,
        sub_slug: impl Into<String>,
        principal: Option<PrincipalRef>,
    ) -> Self {
        let mut slug: String = sub_slug
            .into()
            .chars()
            .map(|c| {
                if c.is_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        slug = slug.trim_matches('_').to_string();
        if slug.is_empty() {
            slug = "task".into();
        }
        let sub_thread = format!("{}:sub:{}", parent.run.thread_id, slug);
        Self {
            run: RunIdentity {
                thread_id: sub_thread,
                turn_id: None,
                parent_run_id: Some(parent.run.thread_id.clone()),
                correlation_id: parent.run.correlation_id.clone(),
            },
            actor: LhActorRole::Subagent,
            context_scope: LhContextScope::Isolated,
            artifacts: Vec::new(),
            uploads: Vec::new(),
            principal,
        }
    }

    /// Convenience form for the common case where a coordinator grants only
    /// a subset of its already-authenticated scopes to an isolated child.
    pub fn subagent_delegate_with_scopes(
        parent: &HarnessRunEnvelope,
        sub_slug: impl Into<String>,
        allowed_scopes: impl IntoIterator<Item = impl AsRef<str>>,
    ) -> Self {
        let principal = parent
            .principal
            .as_ref()
            .map(|principal| principal.attenuate(allowed_scopes));
        Self::subagent_delegate_with_principal(parent, sub_slug, principal)
    }
}

#[cfg(test)]
mod tests {
    use super::{HarnessRunEnvelope, PrincipalRef};

    #[test]
    fn child_envelope_preserves_only_explicitly_attenuated_principal_scopes() {
        let mut parent = HarnessRunEnvelope::lead_thread("root");
        parent.principal = Some(PrincipalRef::verified(
            "agent:lead",
            Some("token-id"),
            ["company_os:tasks", "company_os:memory"],
            Some("operator:owner"),
        ));

        let child = HarnessRunEnvelope::subagent_delegate_with_scopes(
            &parent,
            "child",
            ["company_os:memory", "company_os:unknown"],
        );
        let principal = child.principal.expect("child keeps verified identity");
        assert_eq!(principal.principal, "agent:lead");
        assert_eq!(principal.scopes, ["company_os:memory"]);
        assert_eq!(principal.on_behalf_of.as_deref(), Some("operator:owner"));
        assert_eq!(principal.token_id.as_deref(), Some("token-id"));
    }

    #[test]
    fn principal_reference_serialization_contains_no_bearer_value() {
        let mut envelope = HarnessRunEnvelope::lead_thread("root");
        envelope.principal = Some(PrincipalRef::verified(
            "agent:lead",
            Some("token-id"),
            ["company_os:tasks"],
            None::<String>,
        ));
        let encoded = serde_json::to_string(&envelope).expect("envelope serializes");
        assert!(encoded.contains("token-id"));
        assert!(!encoded.contains("hsmp_"));
    }
}
