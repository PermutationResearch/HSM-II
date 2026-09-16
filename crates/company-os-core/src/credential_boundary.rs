//! Runtime credential and capability boundary for the native Company OS lane.
//!
//! The boundary is deliberately a small, pure configuration object.  It can be
//! constructed from an arbitrary lookup function so startup and admission
//! tests do not need to mutate process-global environment state.

use std::fmt;

pub const MODE_ENV: &str = "HSM_CREDENTIAL_BOUNDARY";
pub const OPENROUTER_API_KEY_ENV: &str = "OPENROUTER_API_KEY";
pub const OPENROUTER_BASE_URL_ENV: &str = "OPENROUTER_BASE_URL";
pub const OPENROUTER_API_BASE_ENV: &str = "OPENROUTER_API_BASE";
pub const PROVIDER_ORDER_ENV: &str = "HSM_LLM_PROVIDER_ORDER";
pub const OPENROUTER_GATEWAY_MODE: &str = "openrouter-gateway-v1";
pub const OPENROUTER_GATEWAY_URL: &str = "http://credential-gateway:3850/api/v1";
pub const NATIVE_WORKER_BACKEND: &str = "hsm_native_worker";

const SAFE_MODEL_TOOLS: &[&str] = &[
    "company_list_tasks",
    "company_create_task",
    "company_update_task",
    "company_memory_search",
    "company_memory_append",
    "company_task_requires_human",
    // Native worker settlement requires this receipt-producing completion
    // tool; it carries no filesystem, shell, network, or discovery authority.
    "finalize_response",
];

const ALTERNATE_PROVIDER_KEYS: &[&str] = &[
    "OPENAI_API_KEY",
    "ANTHROPIC_API_KEY",
    "GEMINI_API_KEY",
    "GOOGLE_API_KEY",
    "MISTRAL_API_KEY",
    "COHERE_API_KEY",
    "DEEPSEEK_API_KEY",
    "GROQ_API_KEY",
    "XAI_API_KEY",
    "TOGETHER_API_KEY",
    "PERPLEXITY_API_KEY",
    "FIREWORKS_API_KEY",
    "CEREBRAS_API_KEY",
    "HSM_SGLANG_API_KEY",
    "HSM_VLLM_API_KEY",
];

const ALTERNATE_ENDPOINTS: &[&str] = &[
    "OLLAMA_URL",
    "OLLAMA_HOST",
    "OPENAI_BASE_URL",
    "ANTHROPIC_BASE_URL",
    "GEMINI_BASE_URL",
    "MISTRAL_BASE_URL",
    "HSM_SGLANG_BASE_URL",
    "HSM_NEMOTRON_SGLANG_BASE_URL",
    "HSM_VLLM_BASE_URL",
];

const DISALLOWED_ENABLEMENT_VARS: &[&str] = &[
    "HSM_EXECUTOR",
    "HSM_EXECUTOR_URL",
    "HSM_EXECUTOR_MCP_URL",
    "HSM_COMPANY_OS_INTEGRATION_EXECUTOR_URL",
    "HSM_EXECUTOR_MCP_COMMAND",
    "HSM_EXECUTOR_MCP_SCRIPT",
    "HSM_EXECUTOR_CONTROL_TOKEN",
    "HSM_VENDOR_CLI_SHIM_CMD",
    "HSM_VENDOR_CLI_EXEC_ALLOWLIST",
    "HSM_VENDOR_CLI_CLAUDE_CODE_BIN",
    "HSM_VENDOR_CLI_CODEX_BIN",
    "HSM_VENDOR_CLI_GEMINI_BIN",
    "HSM_VENDOR_CLI_OPENCODE_BIN",
    "HSM_VENDOR_CLI_CODEX_AUTH_FILE",
    "HSM_VENDOR_CLI_ENV",
    "HSM_VENDOR_CLI_ARGS",
    "HSM_VENDOR_CLI_VERSION",
    "HSM_CODING_WORKER_CMD",
    "HSM_CODING_WORKER_EXEC_ALLOWLIST",
    "HSM_CODING_WORKER_ENV",
    "HSM_CODING_WORKER_ARGS",
    "HSM_CODING_WORKER_VERSION",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CredentialBoundaryMode {
    Disabled,
    OpenRouterGatewayV1,
}

#[derive(Clone, PartialEq, Eq)]
pub struct CredentialBoundaryConfig {
    mode: CredentialBoundaryMode,
    openrouter_api_key: Option<String>,
}

impl fmt::Debug for CredentialBoundaryConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CredentialBoundaryConfig")
            .field("mode", &self.mode)
            .field(
                "openrouter_api_key",
                &self.openrouter_api_key.as_ref().map(|_| "<redacted>"),
            )
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CredentialBoundaryError(String);

impl fmt::Display for CredentialBoundaryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for CredentialBoundaryError {}

impl CredentialBoundaryConfig {
    pub fn from_env() -> Result<Self, CredentialBoundaryError> {
        Self::from_lookup(|name| std::env::var(name).ok())
    }

    pub fn from_lookup<F>(lookup: F) -> Result<Self, CredentialBoundaryError>
    where
        F: Fn(&str) -> Option<String>,
    {
        let mode = lookup(MODE_ENV)
            .map(|value| value.trim().to_ascii_lowercase())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "off".to_owned());
        let mode = match mode.as_str() {
            "off" | "disabled" => CredentialBoundaryMode::Disabled,
            OPENROUTER_GATEWAY_MODE => CredentialBoundaryMode::OpenRouterGatewayV1,
            _ => return Err(Self::error("unknown credential boundary mode")),
        };
        if mode == CredentialBoundaryMode::Disabled {
            return Ok(Self {
                mode,
                openrouter_api_key: None,
            });
        }

        let key = required(&lookup, OPENROUTER_API_KEY_ENV)?;
        if !is_generated_gateway_key(&key) {
            return Err(Self::error(
                "credential boundary requires a generated gateway credential",
            ));
        }
        require_exact(&lookup, OPENROUTER_BASE_URL_ENV, OPENROUTER_GATEWAY_URL)?;
        require_exact(&lookup, OPENROUTER_API_BASE_ENV, OPENROUTER_GATEWAY_URL)?;
        require_exact(&lookup, PROVIDER_ORDER_ENV, "openrouter")?;

        for name in ALTERNATE_PROVIDER_KEYS {
            reject_present(&lookup, name)?;
        }
        for name in ALTERNATE_ENDPOINTS {
            reject_present(&lookup, name)?;
        }
        for name in DISALLOWED_ENABLEMENT_VARS {
            if let Some(value) = lookup(name).filter(|value| enabled(value)) {
                let _ = value;
                return Err(Self::error(
                    "credential boundary rejects alternate executor or vendor enablement",
                ));
            }
        }
        for name in [
            "HSM_OPENROUTER_KEY_MODE",
            "HSM_LLM_KEY_MODE",
            "HSM_COMPANY_OPENROUTER_KEY_MODE",
            "HSM_BYO_OPENROUTER",
        ] {
            if lookup(name).is_some_and(|value| {
                let lower = value.trim().to_ascii_lowercase();
                lower == "byo" || enabled(&lower)
            }) {
                return Err(Self::error("credential boundary rejects BYO credentials"));
            }
        }

        Ok(Self {
            mode,
            openrouter_api_key: Some(key),
        })
    }

    pub const fn mode(&self) -> CredentialBoundaryMode {
        self.mode
    }

    pub const fn mode_label(&self) -> &'static str {
        match self.mode {
            CredentialBoundaryMode::Disabled => "off",
            CredentialBoundaryMode::OpenRouterGatewayV1 => OPENROUTER_GATEWAY_MODE,
        }
    }

    pub const fn is_enforced(&self) -> bool {
        matches!(self.mode, CredentialBoundaryMode::OpenRouterGatewayV1)
    }

    pub fn openrouter_api_key(&self) -> Option<&str> {
        self.openrouter_api_key.as_deref()
    }

    pub fn permits_backend(&self, backend: &str) -> bool {
        !self.is_enforced() || backend.trim() == NATIVE_WORKER_BACKEND
    }

    pub fn permits_model_tool(&self, tool_name: &str) -> bool {
        !self.is_enforced() || SAFE_MODEL_TOOLS.contains(&tool_name)
    }

    pub fn validate_provider(
        &self,
        provider: &str,
        base_url: &str,
        api_key: Option<&str>,
    ) -> Result<(), CredentialBoundaryError> {
        if !self.is_enforced() {
            return Ok(());
        }
        if provider.trim() != "openrouter"
            || base_url != OPENROUTER_GATEWAY_URL
            || api_key != self.openrouter_api_key()
        {
            return Err(Self::error("credential boundary provider admission denied"));
        }
        Ok(())
    }

    fn error(message: &str) -> CredentialBoundaryError {
        CredentialBoundaryError(message.to_owned())
    }
}

fn required<F>(lookup: &F, name: &str) -> Result<String, CredentialBoundaryError>
where
    F: Fn(&str) -> Option<String>,
{
    lookup(name)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| {
            CredentialBoundaryConfig::error("credential boundary configuration is incomplete")
        })
}

fn require_exact<F>(lookup: &F, name: &str, expected: &str) -> Result<(), CredentialBoundaryError>
where
    F: Fn(&str) -> Option<String>,
{
    if lookup(name).as_deref() == Some(expected) {
        Ok(())
    } else {
        Err(CredentialBoundaryConfig::error(
            "credential boundary configuration is incomplete",
        ))
    }
}

fn reject_present<F>(lookup: &F, name: &str) -> Result<(), CredentialBoundaryError>
where
    F: Fn(&str) -> Option<String>,
{
    if lookup(name).is_some_and(|value| !value.trim().is_empty()) {
        Err(CredentialBoundaryConfig::error(
            "credential boundary rejects alternate provider configuration",
        ))
    } else {
        Ok(())
    }
}

fn enabled(value: &str) -> bool {
    let value = value.trim().to_ascii_lowercase();
    !value.is_empty() && !matches!(value.as_str(), "0" | "false" | "no" | "off" | "disabled")
}

fn is_generated_gateway_key(value: &str) -> bool {
    let suffix = value.strip_prefix("hsmgw_");
    suffix.is_some_and(|suffix| {
        suffix.len() == 48
            && suffix
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn config(
        entries: &[(&str, &str)],
    ) -> Result<CredentialBoundaryConfig, CredentialBoundaryError> {
        let values: HashMap<String, String> = entries
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect();
        CredentialBoundaryConfig::from_lookup(|name| values.get(name).cloned())
    }

    fn valid() -> Result<CredentialBoundaryConfig, CredentialBoundaryError> {
        config(&[
            (MODE_ENV, OPENROUTER_GATEWAY_MODE),
            (
                OPENROUTER_API_KEY_ENV,
                "hsmgw_0123456789abcdef0123456789abcdef0123456789abcdef",
            ),
            (OPENROUTER_BASE_URL_ENV, OPENROUTER_GATEWAY_URL),
            (OPENROUTER_API_BASE_ENV, OPENROUTER_GATEWAY_URL),
            (PROVIDER_ORDER_ENV, "openrouter"),
        ])
    }

    #[test]
    fn missing_or_off_preserves_existing_behavior() {
        assert!(!config(&[]).unwrap().is_enforced());
        assert!(!config(&[(MODE_ENV, "off")]).unwrap().is_enforced());
    }

    #[test]
    fn valid_gateway_configuration_is_narrow() {
        let boundary = valid().unwrap();
        assert!(boundary.is_enforced());
        assert!(boundary.permits_backend(NATIVE_WORKER_BACKEND));
        assert!(!boundary.permits_backend("rlm_repl"));
        assert!(boundary.permits_model_tool("company_memory_search"));
        assert!(!boundary.permits_model_tool("company_tool_discover"));
        boundary
            .validate_provider(
                "openrouter",
                OPENROUTER_GATEWAY_URL,
                boundary.openrouter_api_key(),
            )
            .unwrap();
    }

    #[test]
    fn malformed_key_and_alternate_configuration_fail_closed() {
        for (name, value) in [
            (OPENROUTER_API_KEY_ENV, "sk-real-provider-secret"),
            (
                OPENROUTER_BASE_URL_ENV,
                "http://credential-gateway:3850/api/v1/",
            ),
            (OPENROUTER_API_BASE_ENV, "http://other:3850/api/v1"),
            (PROVIDER_ORDER_ENV, "openrouter,ollama"),
            ("OPENAI_API_KEY", "secret"),
            ("OLLAMA_URL", "http://127.0.0.1:11434"),
            ("HSM_VENDOR_CLI_CODEX_BIN", "/usr/bin/codex"),
            ("HSM_EXECUTOR", "1"),
            ("HSM_OPENROUTER_KEY_MODE", "byo"),
        ] {
            let mut entries = vec![
                (MODE_ENV, OPENROUTER_GATEWAY_MODE),
                (
                    OPENROUTER_API_KEY_ENV,
                    "hsmgw_0123456789abcdef0123456789abcdef0123456789abcdef",
                ),
                (OPENROUTER_BASE_URL_ENV, OPENROUTER_GATEWAY_URL),
                (OPENROUTER_API_BASE_ENV, OPENROUTER_GATEWAY_URL),
                (PROVIDER_ORDER_ENV, "openrouter"),
            ];
            if let Some(item) = entries.iter_mut().find(|(key, _)| *key == name) {
                item.1 = value;
            } else {
                entries.push((name, value));
            }
            assert!(config(&entries).is_err(), "{name} must be rejected");
        }
    }
}
