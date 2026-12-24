//! Operator agent-chat runtime snapshot for UI / demos (env-derived, no secrets).
//!
//! The reported `primary_provider` and `llm_providers` order is the
//! **resolved runtime chain** — i.e. what the next `LlmClient::chat` call will
//! actually try, in order. This honors `HSM_LLM_PROVIDER_ORDER` when set so
//! the dashboard never contradicts the runtime.

use serde_json::{json, Value};

/// All providers known to `LlmClient`. The legacy default order (used when
/// `HSM_LLM_PROVIDER_ORDER` is unset) mirrors the precedence in `client.rs`:
/// cloud first (cheap to skip if unconfigured), local last as the always-on
/// fallback.
const ALL_PROVIDERS: &[&str] = &[
    "openai",
    "openrouter",
    "opencode",
    "sglang",
    "vllm",
    "xai",
    "gemini",
    "anthropic",
    "ollama",
];

/// JSON blob merged into `GET /api/company/health` as `agent_runtime`.
pub fn agent_runtime_status_json() -> Value {
    if companion_mode_enabled() {
        return json!({
            "worker": {
                "llm_providers": [],
                "primary_provider": "host-managed",
                "provider_order_source": "companion",
                "default_llm_model": "host-managed",
                "execute_worker": false,
            },
            "harness": {
                "meta_harness_smoke": "bash scripts/company-os-agent-chat-meta-harness-smoke.sh",
                "force_worker_env": "HSM_META_HARNESS_FORCE_WORKER=1",
            },
        });
    }
    let ollama_model =
        crate::model_config::resolve_model_from_env(crate::model_config::defaults::LOCAL_CHAT);
    // Mirrors `LlmProvider::ollama_endpoint` (src/llm/client.rs), which reads
    // only `OLLAMA_URL`. `OLLAMA_HOST` is intentionally not consulted here:
    // the client never reads it, so honoring it would report a host the
    // runtime doesn't actually contact.
    let ollama_host =
        std::env::var("OLLAMA_URL").unwrap_or_else(|_| "http://localhost:11434".to_string());

    let resolved = resolve_provider_chain();
    let default_llm = std::env::var("DEFAULT_LLM_MODEL").unwrap_or_else(|_| ollama_model.clone());

    json!({
        "worker": {
            "llm_providers": resolved.chain,
            "primary_provider": resolved.primary,
            "provider_order_source": resolved.source,
            "ollama_model": ollama_model,
            "ollama_host": ollama_host,
            "default_llm_model": default_llm,
            "execute_worker": true,
        },
        "harness": {
            "meta_harness_smoke": "bash scripts/company-os-agent-chat-meta-harness-smoke.sh",
            "force_worker_env": "HSM_META_HARNESS_FORCE_WORKER=1",
        },
    })
}

pub(crate) fn companion_mode_enabled() -> bool {
    let explicit = std::env::var("HSM_COMPANY_OS_COMPANION")
        .ok()
        .map(|value| {
            matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        })
        .unwrap_or(false);
    explicit
        || std::env::var("COMPANY_OS_PROFILE")
            .ok()
            .map(|value| value.trim().eq_ignore_ascii_case("companion"))
            .unwrap_or(false)
}

struct ResolvedChain {
    chain: Vec<&'static str>,
    primary: &'static str,
    /// "env_override" when HSM_LLM_PROVIDER_ORDER is set, else "default".
    source: &'static str,
}

fn resolve_provider_chain() -> ResolvedChain {
    let env_order = std::env::var("HSM_LLM_PROVIDER_ORDER")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let (requested, source): (Vec<&'static str>, &'static str) = match env_order {
        Some(order) => {
            // Translate caller-supplied names to our static slice so the value
            // is always one of ALL_PROVIDERS (avoids leaking unknown strings).
            let order_lower = order.to_lowercase();
            let mut out: Vec<&'static str> = Vec::new();
            for token in order_lower
                .split(',')
                .map(|t| t.trim())
                .filter(|t| !t.is_empty())
            {
                if let Some(canon) = ALL_PROVIDERS.iter().find(|p| **p == token) {
                    out.push(*canon);
                } else if token == "nemotron_sglang" {
                    out.push("sglang");
                }
            }
            if out.is_empty() {
                // Env var set but matched nothing — fall back to default order.
                (default_order(), "default")
            } else {
                (out, "env_override")
            }
        }
        None => (default_order(), "default"),
    };

    // Drop providers that are missing required credentials. Ollama is always
    // considered available (local default; LlmClient errors only at call time
    // if the daemon isn't reachable).
    let chain: Vec<&'static str> = requested
        .into_iter()
        .filter(|p| provider_available(p))
        .collect();

    // If env_order named only providers that turned out to be unavailable,
    // `LlmClient::slots_from_env` warns and falls through to the full default
    // order rather than pinning to ollama alone — mirror that here so the
    // reported chain matches what the next `chat` call will actually try.
    let (chain, source): (Vec<&'static str>, &'static str) =
        if chain.is_empty() && source == "env_override" {
            (
                default_order()
                    .into_iter()
                    .filter(|p| provider_available(p))
                    .collect::<Vec<&'static str>>(),
                "default",
            )
        } else {
            (chain, source)
        };

    // Last-resort safety net: default_order() always appends "ollama" (always
    // available), so this should be unreachable, but keep primary_provider
    // from ever being empty in the health response.
    let chain = if chain.is_empty() {
        vec!["ollama"]
    } else {
        chain
    };
    let primary = *chain.first().unwrap_or(&"ollama");

    ResolvedChain {
        chain,
        primary,
        source,
    }
}

fn default_order() -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::new();
    if env_nonempty("OPENAI_API_KEY") {
        out.push("openai");
    }
    if env_nonempty("OPENROUTER_API_KEY") {
        out.push("openrouter");
    }
    if env_nonempty("HSM_SGLANG_BASE_URL")
        || env_nonempty("HSM_NEMOTRON_SGLANG_BASE_URL")
        || env_is("HSM_AGENT_CHAT_PROVIDER", &["sglang", "nemotron_sglang"])
    {
        out.push("sglang");
    }
    if env_nonempty("HSM_VLLM_BASE_URL") || env_is("HSM_AGENT_CHAT_PROVIDER", &["vllm"]) {
        out.push("vllm");
    }
    if env_nonempty("XAI_API_KEY") {
        out.push("xai");
    }
    if env_nonempty("GEMINI_API_KEY") || env_nonempty("GOOGLE_API_KEY") {
        out.push("gemini");
    }
    if env_nonempty("ANTHROPIC_API_KEY") {
        out.push("anthropic");
    }
    out.push("ollama");
    out
}

fn provider_available(p: &str) -> bool {
    match p {
        // `LlmProvider::try_openrouter` (src/llm/client.rs) reads only
        // `OPENROUTER_API_KEY`; `HSM_OPENROUTER_API_KEY` alone would make the
        // health snapshot advertise openrouter as available when the runtime
        // will never actually select it.
        "openrouter" => env_nonempty("OPENROUTER_API_KEY"),
        "openai" => env_nonempty("OPENAI_API_KEY"),
        "sglang" => {
            env_nonempty("HSM_SGLANG_API_KEY")
                || env_nonempty("HSM_SGLANG_BASE_URL")
                || env_nonempty("HSM_NEMOTRON_SGLANG_BASE_URL")
                || env_is("HSM_AGENT_CHAT_PROVIDER", &["sglang", "nemotron_sglang"])
        }
        "vllm" => {
            env_nonempty("HSM_VLLM_API_KEY")
                || env_nonempty("HSM_VLLM_BASE_URL")
                || env_is("HSM_AGENT_CHAT_PROVIDER", &["vllm"])
        }
        "anthropic" => env_nonempty("ANTHROPIC_API_KEY"),
        "xai" => env_nonempty("XAI_API_KEY"),
        "gemini" => env_nonempty("GEMINI_API_KEY") || env_nonempty("GOOGLE_API_KEY"),
        "ollama" | "opencode" => true,
        _ => false,
    }
}

fn env_is(key: &str, values: &[&str]) -> bool {
    std::env::var(key)
        .ok()
        .map(|s| {
            let needle = s.trim().to_ascii_lowercase();
            values.iter().any(|v| *v == needle)
        })
        .unwrap_or(false)
}

fn env_nonempty(key: &str) -> bool {
    std::env::var(key)
        .ok()
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clear_provider_env() {
        for k in [
            "HSM_LLM_PROVIDER_ORDER",
            "OPENROUTER_API_KEY",
            "HSM_OPENROUTER_API_KEY",
            "OPENAI_API_KEY",
            "HSM_SGLANG_API_KEY",
            "HSM_SGLANG_BASE_URL",
            "HSM_NEMOTRON_SGLANG_BASE_URL",
            "HSM_VLLM_API_KEY",
            "HSM_VLLM_BASE_URL",
            "HSM_AGENT_CHAT_PROVIDER",
            "ANTHROPIC_API_KEY",
            "XAI_API_KEY",
            "GEMINI_API_KEY",
            "GOOGLE_API_KEY",
            "HSM_COMPANY_OS_COMPANION",
            "COMPANY_OS_PROFILE",
        ] {
            std::env::remove_var(k);
        }
    }

    // The provider-resolution tests mutate process-global env, so they must be
    // serialized. We use a single `#[test]` that runs the cases in sequence
    // rather than fight with cargo test's parallel runner.
    #[test]
    fn resolved_chain_respects_env_override_and_filters_missing_keys() {
        // 1. No env: only ollama
        clear_provider_env();
        let r = resolve_provider_chain();
        assert_eq!(r.chain, vec!["ollama"]);
        assert_eq!(r.primary, "ollama");
        assert_eq!(r.source, "default");

        // 2. Cloud keys set, no override: cloud first
        clear_provider_env();
        std::env::set_var("OPENROUTER_API_KEY", "x");
        let r = resolve_provider_chain();
        assert_eq!(r.primary, "openrouter");
        assert!(r.chain.contains(&"ollama"));
        assert_eq!(r.source, "default");

        // 3. Override forces ollama-only chain even when cloud keys are present
        clear_provider_env();
        std::env::set_var("OPENROUTER_API_KEY", "x");
        std::env::set_var("HSM_LLM_PROVIDER_ORDER", "ollama");
        let r = resolve_provider_chain();
        assert_eq!(r.chain, vec!["ollama"]);
        assert_eq!(r.primary, "ollama");
        assert_eq!(r.source, "env_override");

        // 4. Override naming an unconfigured cloud provider — filtered out,
        //    falls back to the safe default (ollama).
        clear_provider_env();
        std::env::set_var("HSM_LLM_PROVIDER_ORDER", "openai,anthropic");
        let r = resolve_provider_chain();
        assert_eq!(r.chain, vec!["ollama"]);
        assert_eq!(r.primary, "ollama");

        // 5. Empty env var → treated as unset
        clear_provider_env();
        std::env::set_var("HSM_LLM_PROVIDER_ORDER", "");
        let r = resolve_provider_chain();
        assert_eq!(r.source, "default");

        // 6. SGLang is an OpenAI-compatible local provider, so it should be
        //    visible as its own runtime lane with a dummy/local key.
        clear_provider_env();
        std::env::set_var("HSM_LLM_PROVIDER_ORDER", "sglang");
        std::env::set_var("HSM_SGLANG_API_KEY", "local-sglang");
        let r = resolve_provider_chain();
        assert_eq!(r.chain, vec!["sglang"]);
        assert_eq!(r.primary, "sglang");
        assert_eq!(r.source, "env_override");

        // 7. vLLM is another explicit local OpenAI-compatible provider and
        //    must remain visible instead of falling back to Ollama.
        clear_provider_env();
        std::env::set_var("HSM_LLM_PROVIDER_ORDER", "vllm");
        std::env::set_var("HSM_VLLM_BASE_URL", "http://127.0.0.1:8000/v1");
        let r = resolve_provider_chain();
        assert_eq!(r.chain, vec!["vllm"]);
        assert_eq!(r.primary, "vllm");
        assert_eq!(r.source, "env_override");

        // 8. Companion mode never advertises or selects a native model lane,
        // even when the parent shell contains provider credentials.
        clear_provider_env();
        std::env::set_var("OPENROUTER_API_KEY", "x");
        std::env::set_var("HSM_COMPANY_OS_COMPANION", "1");
        let status = agent_runtime_status_json();
        assert_eq!(status["worker"]["execute_worker"], false);
        assert_eq!(status["worker"]["llm_providers"], json!([]));
        assert_eq!(status["worker"]["primary_provider"], "host-managed");

        clear_provider_env();
    }
}
