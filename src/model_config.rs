//! Provider-neutral model selection helpers.
//!
//! Environment resolution belongs outside concrete provider SDK adapters so
//! the canonical Company OS runtime can select a model without linking them.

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
