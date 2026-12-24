//! Provider-neutral model selection helpers.
//!
//! Environment resolution belongs outside concrete provider SDK adapters so
//! the canonical Company OS runtime can select a model without linking them.
//!
//! [`defaults`] is the only place a last-resort model name may be written.
//! `scripts/hooks/model-fallback-literals.py` refuses inline fallbacks
//! anywhere else, so moving to a newer model is a one-line change here (or an
//! environment variable) instead of a search through call sites.

/// Last-resort model names, used only when neither the environment nor a
/// company's adopted model (`company_active_model`, set through the
/// swap-parity gate in `company_os::model_governance`) names one.
///
/// Each constant is a role, not a vendor choice. Changing a value changes the
/// behaviour of every caller in that role at once.
pub mod defaults {
    /// OpenAI-compatible remote chat: `LlmClient`, self-improvement candidate
    /// scoring, trace-to-skill lessons, and the autoreason batch tool.
    pub const REMOTE_CHAT: &str = "gpt-4o-mini";
    /// Local Ollama chat when no model is configured.
    pub const LOCAL_CHAT: &str = "llama3.2";
    /// Small local Ollama model that replaces a cloud id which reached the
    /// local-only path.
    pub const LOCAL_SMALL_CHAT: &str = "qwen3.5:4b";
    /// Local Ollama model suggested and used when auto-detection finds no
    /// installed chat model or cannot reach Ollama.
    pub const LOCAL_DETECT_FALLBACK: &str = "qwen3.5:9b";
    /// Local Ollama coding model for the coder assistant agent loop.
    pub const LOCAL_CODER: &str = "hf.co/bartowski/Qwen2.5-Coder-7B-Instruct-GGUF:Q4_K_M";
    /// Ollama-hosted cloud coding model for the Ollama client and the LLM
    /// council.
    pub const OLLAMA_CLOUD_CODER: &str = "qwen3-coder:480b-cloud";
    /// Ralph council worker and verifier.
    pub const COUNCIL_WORKER: &str = "qwen2.5:14b";
    /// Local embedding model for company memory vectors. Changing it changes
    /// vector identity, so stored vectors stop being comparable.
    pub const LOCAL_EMBEDDING: &str = "qwen3-embedding:0.6b";
}

/// The only OpenCode route admitted without a company provider credential.
pub const OPENCODE_FREE_MODEL: &str = "opencode/deepseek-v4.1-flash-free";

/// Resolve the preferred model name from environment without I/O.
///
/// `HSM_AGENT_CHAT_MODEL` is the provider-neutral override. `OLLAMA_MODEL`
/// remains a compatibility fallback while historical callers migrate.
pub fn resolve_model_from_env(fallback: &str) -> String {
    resolve_model(
        std::env::var("HSM_AGENT_CHAT_MODEL").ok(),
        std::env::var("OLLAMA_MODEL").ok(),
        fallback,
    )
}

fn resolve_model(
    hsm_model: Option<String>,
    legacy_ollama: Option<String>,
    fallback: &str,
) -> String {
    hsm_model
        .filter(|model| !model.trim().is_empty() && model != "auto")
        .or_else(|| legacy_ollama.filter(|model| !model.trim().is_empty() && model != "auto"))
        .unwrap_or_else(|| fallback.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallback_is_used_without_provider_override() {
        assert_eq!(resolve_model(None, None, "fallback"), "fallback");
        assert_eq!(
            resolve_model(Some("auto".into()), Some("".into()), "fallback"),
            "fallback"
        );
    }

    #[test]
    fn provider_neutral_override_precedes_legacy_ollama_name() {
        assert_eq!(
            resolve_model(Some("canonical".into()), Some("legacy".into()), "fallback"),
            "canonical"
        );
    }
}
