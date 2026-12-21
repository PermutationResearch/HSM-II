//! Cache-stable prompt prefix contract (bead `hsm-runtime-parity-sagent-5pxt.8`).
//!
//! Provider prompt caches key on the byte-exact prefix of a request: the
//! system prompt followed by the serialized tool definitions. Company OS
//! keeps that prefix stable by construction — the executor prepends one
//! fixed system prompt every turn, and per-task material (directive, memory,
//! charter) arrives as later user/tool content — but nothing pinned it. This
//! module makes the prefix a value with a digest so the contract is
//! recorded on every subagent spawn and asserted by tests.
//!
//! A "hot" child reuses its parent's prefix byte for byte (same system
//! prompt, role charter delivered through the task specification), so the
//! parent's cached prefix serves the child. A "cold" child carries its own
//! prefix and pays the cache miss once.

use serde::Serialize;
use sha2::{Digest, Sha256};

/// The AgentChat runtime's system prompt. One literal, never templated.
pub const AGENT_CHAT_SYSTEM_PROMPT: &str = "You are the governed Company OS AgentChat runtime. Resolve company integrations with `company_tool_discover`, `company_tool_describe`, and `company_tool_call`. Native tool schemas are deferred: call `tool_search` with a query to activate the tools you need, then call them. For enterprise analytics, business meaning comes from the versioned semantic contract, ahead of chat summaries or later unsupported claims. Read `company_analytics_contract_get` for the exact query version and retain its digest and evidence requirements. A draft or a chat correction is not certification. Use `company_analytics_compile` for supported questions and `company_sql_query` with the exact approved version, parameters and instance certificate; missing certification or reconciliation is a refusal, never permission to guess SQL or numbers. In the governed-analytics profile these three business tools and session-scoped `recall_tool_output` form the analytics surface; use them directly when discovery is unavailable. If a result is a spill preview, recover its exact content with `recall_tool_output` using the provided locator and digest, continuing pages until complete. A preview is not the complete contract or result. For email, use only the managed company account, read the live source message before drafting, never open Outlook as a desktop app, and never claim a send without a provider delivery receipt. Every effect must go through a registered tool; never claim an effect that did not return successfully. When the harness backgrounds a tool call, it queues the completed result as a user follow-up and injects it before the next model call after it lands; you do not need to look for it. Completion results are durable. Idle threads resume under their original authority after revalidation; results requiring renewed authority remain queued for an authenticated obtain.";

/// Whether a child inherits its parent's prefix or carries its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PromptPrefixMode {
    Hot,
    Cold,
}

impl PromptPrefixMode {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Hot => "hot",
            Self::Cold => "cold",
        }
    }
}

/// The byte-exact prefix a run's provider requests start with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PromptPrefix {
    system_prompt: String,
    role_charter: Option<String>,
}

impl PromptPrefix {
    /// The AgentChat prefix every governed AgentChat run uses.
    #[must_use]
    pub fn agent_chat() -> Self {
        Self {
            system_prompt: AGENT_CHAT_SYSTEM_PROMPT.to_owned(),
            role_charter: None,
        }
    }

    /// A prefix that bakes a role charter into the system prompt. Cold by
    /// definition: its bytes differ from the parent's.
    #[must_use]
    pub fn with_charter(mut self, charter: impl Into<String>) -> Self {
        self.role_charter = Some(charter.into());
        self
    }

    /// The exact system-prompt text handed to the executor.
    #[must_use]
    pub fn render(&self) -> String {
        match &self.role_charter {
            None => self.system_prompt.clone(),
            Some(charter) => format!("{}\n\n{charter}", self.system_prompt),
        }
    }

    /// `sha256:<hex>` over the rendered prefix; equal digests mean equal bytes.
    #[must_use]
    pub fn digest(&self) -> String {
        let mut hasher = Sha256::new();
        hasher.update(self.render().as_bytes());
        format!("sha256:{:x}", hasher.finalize())
    }

    /// How a child with this prefix relates to `parent`.
    #[must_use]
    pub fn mode_relative_to(&self, parent: &PromptPrefix) -> PromptPrefixMode {
        if self.digest() == parent.digest() {
            PromptPrefixMode::Hot
        } else {
            PromptPrefixMode::Cold
        }
    }
}

/// The prefix a delegated child runs under today: the parent's AgentChat
/// prefix. The role charter travels in the child task's specification, not
/// in the system prompt, so every child is hot.
#[must_use]
pub fn child_prompt_prefix() -> PromptPrefix {
    PromptPrefix::agent_chat()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_prefix_digest_is_stable_for_the_same_prefix() {
        let a = PromptPrefix::agent_chat();
        let b = PromptPrefix::agent_chat();
        assert_eq!(a.digest(), b.digest());
        assert!(a.digest().starts_with("sha256:"));
        assert_eq!(a.render(), AGENT_CHAT_SYSTEM_PROMPT);
    }

    #[test]
    fn prompt_prefix_explains_background_completion_without_polling() {
        let prompt = PromptPrefix::agent_chat().render();
        assert!(prompt.contains("queues the completed result as a user follow-up"));
        assert!(prompt.contains("before the next model call after it lands"));
        assert!(prompt.contains("Completion results are durable."));
        assert!(prompt.contains(
            "results requiring renewed authority remain queued for an authenticated obtain"
        ));
    }

    /// The AgentChat executor runs deferred tool discovery: `ProviderTurnExecutor`
    /// defaults `deferred_tool_discovery` on and `src/company_os/http_companies.rs`
    /// never disables it, so `tool_search` is the only tool schema the provider
    /// receives on the first turn. The prompt must therefore name that mechanism
    /// instead of denying it. The wire half of this contract is asserted against a
    /// real provider request in `tests/agent_chat_route.rs`
    /// (`canonical_agent_chat_route_preserves_authority_journals_and_settlement`).
    #[test]
    fn agent_chat_prompt_names_the_deferred_discovery_mechanism() {
        let prompt = PromptPrefix::agent_chat().render();
        assert!(
            prompt.contains("`tool_search`"),
            "the AgentChat prompt must instruct the model to activate deferred tools: {prompt}"
        );
        assert!(
            !prompt.contains("no separate tool_search tool"),
            "the AgentChat prompt must not deny the discovery mechanism the executor exposes: {prompt}"
        );
    }

    #[test]
    fn a_hot_child_inherits_the_parents_prefix_digest() {
        let parent = PromptPrefix::agent_chat();
        let child = child_prompt_prefix();
        assert_eq!(child.digest(), parent.digest());
        assert_eq!(child.mode_relative_to(&parent), PromptPrefixMode::Hot);
    }

    #[test]
    fn a_cold_child_differs_and_is_recorded_as_such() {
        let parent = PromptPrefix::agent_chat();
        let cold = PromptPrefix::agent_chat().with_charter("You are the scout.");
        assert_ne!(cold.digest(), parent.digest());
        assert_eq!(cold.mode_relative_to(&parent), PromptPrefixMode::Cold);
        assert!(cold.render().ends_with("You are the scout."));
        assert_eq!(PromptPrefixMode::Cold.as_str(), "cold");
    }
}
