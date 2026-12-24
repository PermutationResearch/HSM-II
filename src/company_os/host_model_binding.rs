//! Host-authoritative model identity captured at run admission.
//!
//! A model name by itself is not authority.  A [`HostModelBinding`] couples the
//! effective model to the host that selected it, a non-secret attestation
//! reference, and an explicit fallback policy.  The value is serialized into
//! the immutable run metadata snapshot; callers may not replace it with a
//! metadata patch.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub const HOST_MODEL_BINDING_SCHEMA_V1: &str = "hsm.company_os.host_model_binding.v1";
pub const HOST_MODEL_BINDING_META_KEY: &str = "host_model_binding";

/// The only authorities currently admitted by Company OS.
pub const SOURCE_CODEX_HOST: &str = "codex_host";
pub const SOURCE_CLAUDE_HOST: &str = "claude_host";
pub const SOURCE_ZERON_SELECTED: &str = "zeron_selected";
pub const SOURCE_TERMINAL_SELECTED: &str = "terminal_selected";
pub const SOURCE_COMPANY_ADOPTED_FALLBACK: &str = "company_adopted_fallback";

/// Provider/adapter identities that Zeron may attest directly.  These names
/// describe the selected host lane, not an implicit Company OS credential
/// route; the selected adapter still has to be admitted separately before it
/// can execute.  Keep this list deliberately small and explicit so a typo or
/// arbitrary caller-supplied provider cannot widen the execution surface.
pub fn is_admitted_zeron_provider(provider: &str) -> bool {
    matches!(
        provider.trim().to_ascii_lowercase().as_str(),
        "anthropic"
            | "google"
            | "gemini"
            | "ollama"
            | "openai"
            | "openrouter"
            | "claude"
            | "claude-code"
            | "codex"
            | "pi"
            | "omp"
            | "subs"
            | "subscription"
            | "local"
    )
}

/// Return whether a binding's host authority agrees with the run lane that is
/// about to consume it.  Shape validation alone is insufficient here: a valid
/// Claude binding must not be attached to a Codex run, and a Zeron picker
/// binding must not silently become a generic Company OS worker binding.
///
/// The worker/unattended lane is deliberately the only lane that may carry a
/// Company-adopted fallback.  Its external-system label is intentionally not
/// constrained because scheduler integrations use several historical names;
/// the execution mode is the authority for that exception.
pub fn binding_matches_run(
    binding: &HostModelBinding,
    external_system: &str,
    meta: &Value,
) -> bool {
    if binding.source == SOURCE_COMPANY_ADOPTED_FALLBACK {
        return matches!(
            meta.get("execution_mode").and_then(Value::as_str),
            Some("worker" | "unattended")
        );
    }

    let external_system = external_system.trim().to_ascii_lowercase();
    match binding.source.as_str() {
        SOURCE_CODEX_HOST => matches!(
            external_system.as_str(),
            "codex" | "codex_host" | "codex_harness"
        ),
        SOURCE_CLAUDE_HOST => matches!(
            external_system.as_str(),
            "claude" | "claude_host" | "claude_cli" | "claude_harness"
        ),
        SOURCE_TERMINAL_SELECTED => external_system == "companyos-terminal",
        SOURCE_ZERON_SELECTED => {
            // These labels identify the desktop/ACP host itself and can carry
            // any admitted Zeron provider.  Provider-specific labels are
            // accepted only when they agree with the selected provider below.
            if matches!(
                external_system.as_str(),
                "zeron" | "zeron_host" | "zeron_desktop" | "zeron-desktop" | "zeron_harness"
            ) {
                return true;
            }
            match binding.provider.trim().to_ascii_lowercase().as_str() {
                "subs" | "subscription" => {
                    matches!(external_system.as_str(), "subs" | "subscription")
                }
                "local" | "ollama" => {
                    matches!(external_system.as_str(), "local" | "ollama")
                }
                "claude-code" => matches!(external_system.as_str(), "claude-code"),
                provider => external_system == provider,
            }
        }
        _ => false,
    }
}

/// A JSON-compatible, immutable model binding.  `model` and
/// `effective_model` intentionally both appear in the wire shape: the former
/// is the historical Company OS field and the latter makes requested/effective
/// routing explicit for receipts and provider adapters.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct HostModelBinding {
    pub schema: String,
    pub provider: String,
    pub model: String,
    pub source: String,
    pub attestation: HostModelAttestation,
    pub fallback_policy: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested_model: Option<String>,
    pub effective_model: String,
}

/// Attestation contains only a host/authority label and a stable reference or
/// digest.  It must never contain a provider credential or bearer token.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct HostModelAttestation {
    pub authority: String,
    pub reference: String,
}

impl HostModelBinding {
    /// Construct an attended host selection without consulting a Company OS
    /// default.  The caller must supply the host's own selected provider and
    /// model; admission then validates the authority/source pairing.
    pub fn host_selected(
        source: &str,
        provider: &str,
        model: &str,
        attestation_reference: &str,
    ) -> Result<Self, String> {
        let authority =
            match source {
                SOURCE_CODEX_HOST => "codex",
                SOURCE_CLAUDE_HOST => "claude",
                SOURCE_ZERON_SELECTED => "zeron",
                SOURCE_TERMINAL_SELECTED => "companyos_terminal",
                _ => return Err(
                    "host_selected requires a Codex, Claude, Zeron, or Company OS terminal source"
                        .into(),
                ),
            };
        validate_token("provider", provider)?;
        validate_token("model", model)?;
        validate_token("attestation reference", attestation_reference)?;
        let binding = Self {
            schema: HOST_MODEL_BINDING_SCHEMA_V1.into(),
            provider: provider.trim().into(),
            model: model.trim().into(),
            source: source.into(),
            attestation: HostModelAttestation {
                authority: authority.into(),
                reference: attestation_reference.trim().into(),
            },
            fallback_policy: "deny".into(),
            fallback_reason: None,
            requested_model: Some(model.trim().into()),
            effective_model: model.trim().into(),
        };
        binding.validate_for_event()?;
        Ok(binding)
    }

    /// Construct the only binding permitted for unattended Company OS work:
    /// the model currently adopted through the parity-gated company ledger.
    pub fn company_adopted_fallback(model: &str) -> Result<Self, String> {
        let order = std::env::var("HSM_LLM_PROVIDER_ORDER").unwrap_or_default();
        Self::adopted_for_order(model, &order)
    }

    fn adopted_for_order(model: &str, order: &str) -> Result<Self, String> {
        let model = model.trim();
        validate_token("model", model)?;
        let lower_model = model.to_ascii_lowercase();
        // Hosted Company gateway calls execute through OpenRouter. The vendor
        // prefix belongs to the model ID; sealing it as the provider would
        // deny the actual transport at provider-capacity admission.
        let prefix = model
            .split_once('/')
            .map(|(prefix, _)| prefix.to_ascii_lowercase());
        // A dedicated local server serves the full configured model ID, including
        // vendor namespaces. Never infer a hosted destination from that namespace.
        let order = order
            .trim_matches(|c: char| c == ',' || c.is_whitespace())
            .to_ascii_lowercase();
        let provider = if order == "ollama" {
            "ollama"
        } else if order == "vllm" {
            "vllm"
        } else if matches!(order.as_str(), "sglang" | "nemotron_sglang") {
            "sglang"
        } else if model == crate::model_config::OPENCODE_FREE_MODEL {
            "opencode"
        } else if lower_model.contains(":cloud") || lower_model.contains("-cloud") {
            "ollama"
        } else if lower_model.ends_with(":free") {
            "openrouter"
        } else if let Some(prefix) = prefix.as_deref() {
            match prefix {
                "ollama" | "local" => "ollama",
                "vllm" | "sglang" => prefix,
                _ => "openrouter",
            }
        } else if lower_model.starts_with("gpt-")
            || lower_model.starts_with("o1")
            || lower_model.starts_with("o3")
            || lower_model.starts_with("claude-")
            || lower_model.starts_with("gemini-")
        {
            "openrouter"
        } else {
            "ollama"
        }
        .to_owned();
        Ok(Self {
            schema: HOST_MODEL_BINDING_SCHEMA_V1.into(),
            provider,
            model: model.into(),
            source: SOURCE_COMPANY_ADOPTED_FALLBACK.into(),
            attestation: HostModelAttestation {
                authority: "company_os".into(),
                reference: format!("company_active_model:{model}"),
            },
            fallback_policy: "company_adopted".into(),
            fallback_reason: Some(
                "no attended host authority; parity-gated company fallback".into(),
            ),
            requested_model: None,
            effective_model: model.into(),
        })
    }

    /// Derive the binding for one call stepped down the spend degradation
    /// ladder. Only a company-adopted fallback may be degraded: attended host
    /// selections deny model fallback. The adopted model stays the requested
    /// identity (`model` / `requested_model`) and the rung becomes the
    /// effective model, so receipts show both. The derived binding is scoped
    /// to the stepped-down call; the run's admitted snapshot is unchanged.
    pub fn spend_degraded(&self, effective_model: &str, reason: &str) -> Result<Self, String> {
        if self.source != SOURCE_COMPANY_ADOPTED_FALLBACK {
            return Err(format!(
                "{} binding denies model fallback; spend degradation is refused",
                self.source
            ));
        }
        let rung = Self::company_adopted_fallback(effective_model)?;
        let reason: String = reason.trim().chars().take(512).collect();
        let binding = Self {
            provider: rung.provider,
            requested_model: Some(self.model.clone()),
            effective_model: rung.effective_model,
            fallback_reason: Some(reason),
            ..self.clone()
        };
        binding.validate_for_event()?;
        Ok(binding)
    }

    /// Parse and validate a binding supplied at admission.  A company-adopted
    /// fallback is checked against the current ledger model when one is known;
    /// this prevents a caller from labelling an arbitrary model as adopted.
    pub fn parse(value: &Value, active_company_model: Option<&str>) -> Result<Self, String> {
        let binding: Self = serde_json::from_value(value.clone())
            .map_err(|_| "host_model_binding must match schema v1".to_string())?;
        binding.validate(active_company_model)?;
        Ok(binding)
    }

    pub fn validate(&self, active_company_model: Option<&str>) -> Result<(), String> {
        self.validate_inner(active_company_model, true)
    }

    /// Validate the self-contained shape carried by a runtime event.  An
    /// event is often persisted after the admission transaction, so it cannot
    /// re-query the current company projection; the admission-time
    /// `validate` call remains the authority for checking the adopted model.
    pub fn validate_for_event(&self) -> Result<(), String> {
        self.validate_inner(None, false)
    }

    /// Validate the model identity reported by a provider response against
    /// the immutable admission snapshot. Providers are not allowed to
    /// silently substitute a model after admission; a mismatch is a hard
    /// execution error so the receipt cannot claim authority it did not use.
    pub fn validate_observed_model(&self, observed_model: &str) -> Result<(), String> {
        let observed_model = observed_model.trim();
        validate_token("observed_model", observed_model)?;
        if observed_model != self.effective_model {
            return Err(format!(
                "provider reported model {observed_model:?}, contradicting bound effective_model {:?}",
                self.effective_model
            ));
        }
        Ok(())
    }

    fn validate_inner(
        &self,
        active_company_model: Option<&str>,
        require_active_company_model: bool,
    ) -> Result<(), String> {
        if self.schema != HOST_MODEL_BINDING_SCHEMA_V1 {
            return Err("host_model_binding schema is unsupported".into());
        }
        validate_token("provider", &self.provider)?;
        validate_token("model", &self.model)?;
        validate_token("effective_model", &self.effective_model)?;
        if let Some(requested) = self.requested_model.as_deref() {
            validate_token("requested_model", requested)?;
        }
        validate_token("source", &self.source)?;
        validate_token("fallback_policy", &self.fallback_policy)?;
        validate_token("attestation authority", &self.attestation.authority)?;
        validate_token("attestation reference", &self.attestation.reference)?;
        if let Some(reason) = self.fallback_reason.as_deref() {
            let reason = reason.trim();
            if reason.is_empty() || reason.len() > 512 || reason.chars().any(char::is_control) {
                return Err(
                    "host_model_binding fallback_reason must be 1-512 non-control characters"
                        .into(),
                );
            }
        }

        let expected_authority = match self.source.as_str() {
            SOURCE_CODEX_HOST => {
                if self.provider != "codex" {
                    return Err("codex_host binding requires provider codex".into());
                }
                "codex"
            }
            SOURCE_CLAUDE_HOST => {
                if self.provider != "claude" {
                    return Err("claude_host binding requires provider claude".into());
                }
                "claude"
            }
            SOURCE_ZERON_SELECTED => {
                if !is_admitted_zeron_provider(&self.provider) {
                    return Err(
                        "zeron_selected binding provider is not an admitted Zeron lane".into(),
                    );
                }
                "zeron"
            }
            SOURCE_TERMINAL_SELECTED => {
                if !is_admitted_zeron_provider(&self.provider) {
                    return Err(
                        "terminal_selected binding provider is not an admitted terminal lane"
                            .into(),
                    );
                }
                "companyos_terminal"
            }
            SOURCE_COMPANY_ADOPTED_FALLBACK => "company_os",
            _ => return Err("host_model_binding source is not admitted".into()),
        };
        if self.model != self.effective_model
            && (self.source != SOURCE_COMPANY_ADOPTED_FALLBACK
                || self.requested_model.as_deref() != Some(self.model.as_str()))
        {
            return Err(
                "host_model_binding model/effective_model contradict without an explicit fallback request".into(),
            );
        }
        if let Some(requested) = self.requested_model.as_deref() {
            // `model` is the caller's requested identity for an explicit
            // fallback and the historical model field for a host selection.
            // It must never be possible to attest to one requested model while
            // routing another through the same immutable snapshot.
            if requested != self.model {
                return Err("host_model_binding requested_model contradicts model".into());
            }
        }
        if self.attestation.authority != expected_authority {
            return Err("host_model_binding attestation authority contradicts source".into());
        }

        match self.source.as_str() {
            SOURCE_CODEX_HOST
            | SOURCE_CLAUDE_HOST
            | SOURCE_ZERON_SELECTED
            | SOURCE_TERMINAL_SELECTED => {
                if self.fallback_policy != "deny" {
                    return Err("host-selected binding must use fallback_policy deny".into());
                }
                if self.fallback_reason.is_some() {
                    return Err("host-selected binding cannot carry a fallback reason".into());
                }
            }
            SOURCE_COMPANY_ADOPTED_FALLBACK => {
                if self.fallback_policy != "company_adopted" {
                    return Err(
                        "company fallback binding must use fallback_policy company_adopted".into(),
                    );
                }
                if require_active_company_model {
                    let Some(active) = active_company_model else {
                        return Err("company fallback requires an adopted company model".into());
                    };
                    if active != self.effective_model {
                        return Err("company fallback contradicts the adopted company model".into());
                    }
                    let adopted = Self::company_adopted_fallback(active)?;
                    if self.provider != adopted.provider {
                        return Err("company fallback contradicts the adopted provider".into());
                    }
                    if self.attestation != adopted.attestation {
                        return Err(
                            "company fallback contradicts the adopted model reference".into()
                        );
                    }
                }
                if self
                    .fallback_reason
                    .as_deref()
                    .map(str::trim)
                    .is_none_or(str::is_empty)
                {
                    return Err("company fallback requires a fallback reason".into());
                }
            }
            _ => unreachable!(),
        }
        Ok(())
    }

    /// Return a normalized snapshot suitable for insertion into `agent_runs`.
    /// The duplicated provider/model fields preserve existing projections while
    /// the nested object is the authoritative contract.
    pub fn attach_to_meta(&self, meta: &mut Value) {
        if let Some(object) = meta.as_object_mut() {
            object.insert(HOST_MODEL_BINDING_META_KEY.into(), json!(self));
            object.insert("provider".into(), Value::String(self.provider.clone()));
            object.insert("model".into(), Value::String(self.effective_model.clone()));
            object.insert("model_source".into(), Value::String(self.source.clone()));
            object.insert(
                "requested_model".into(),
                self.requested_model
                    .clone()
                    .map(Value::String)
                    .unwrap_or(Value::Null),
            );
            object.insert(
                "effective_model".into(),
                Value::String(self.effective_model.clone()),
            );
            if let Some(reason) = &self.fallback_reason {
                object.insert("fallback_reason".into(), Value::String(reason.clone()));
            }
        }
    }
}

fn validate_token(field: &str, value: &str) -> Result<(), String> {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.len() > 256 || trimmed.chars().any(char::is_whitespace) {
        return Err(format!(
            "host_model_binding {field} must be 1-256 non-whitespace characters"
        ));
    }
    if trimmed.chars().any(char::is_control) {
        return Err(format!(
            "host_model_binding {field} contains a control character"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opencode_free_binding_preserves_the_cli_provider() {
        let model = "opencode/deepseek-v4.1-flash-free";
        let binding = HostModelBinding::company_adopted_fallback(model).unwrap();
        assert_eq!(binding.provider, "opencode");
        assert_eq!(binding.effective_model, model);
        assert_eq!(
            HostModelBinding::company_adopted_fallback("deepseek/deepseek-v4.1-flash")
                .unwrap()
                .provider,
            "openrouter"
        );
    }

    fn binding(source: &str, provider: &str) -> Value {
        json!({
            "schema": HOST_MODEL_BINDING_SCHEMA_V1,
            "provider": provider,
            "model": "anthropic/claude-opus-5",
            "source": source,
            "attestation": {"authority": if source == SOURCE_CODEX_HOST { "codex" } else if source == SOURCE_CLAUDE_HOST { "claude" } else if source == SOURCE_ZERON_SELECTED { "zeron" } else if source == SOURCE_TERMINAL_SELECTED { "companyos_terminal" } else { "company_os" }, "reference": "sha256:host-attestation"},
            "fallback_policy": if source == SOURCE_COMPANY_ADOPTED_FALLBACK { "company_adopted" } else { "deny" },
            "fallback_reason": if source == SOURCE_COMPANY_ADOPTED_FALLBACK { Some("no attended host") } else { None::<&str> },
            "requested_model": null,
            "effective_model": "anthropic/claude-opus-5"
        })
    }

    #[test]
    fn host_bindings_validate_authority_and_are_normalized_into_metadata() {
        let parsed = HostModelBinding::parse(&binding(SOURCE_CODEX_HOST, "codex"), None).unwrap();
        let mut meta = json!({"caller_note":"kept"});
        parsed.attach_to_meta(&mut meta);
        assert_eq!(meta["provider"], "codex");
        assert_eq!(meta["model_source"], SOURCE_CODEX_HOST);
        assert_eq!(
            meta[HOST_MODEL_BINDING_META_KEY]["effective_model"],
            meta["model"]
        );
    }

    #[test]
    fn contradictory_provider_or_authority_is_rejected() {
        assert!(HostModelBinding::parse(&binding(SOURCE_CODEX_HOST, "claude"), None).is_err());
        let mut value = binding(SOURCE_CLAUDE_HOST, "claude");
        value["attestation"]["authority"] = json!("codex");
        assert!(HostModelBinding::parse(&value, None).is_err());
    }

    #[test]
    fn company_fallback_requires_the_adopted_model_and_reason() {
        let mut value = binding(SOURCE_COMPANY_ADOPTED_FALLBACK, "openrouter");
        assert!(HostModelBinding::parse(&value, Some("anthropic/claude-opus-5")).is_err());
        value["attestation"]["reference"] = json!("company_active_model:anthropic/claude-opus-5");
        assert!(HostModelBinding::parse(&value, None).is_err());
        assert!(HostModelBinding::parse(&value, Some("other/model")).is_err());
        assert!(HostModelBinding::parse(&value, Some("anthropic/claude-opus-5")).is_ok());
    }

    #[test]
    fn fallback_reason_is_bounded_human_text_not_a_model_token() {
        let mut value = binding(SOURCE_COMPANY_ADOPTED_FALLBACK, "openrouter");
        value["attestation"]["reference"] = json!("company_active_model:anthropic/claude-opus-5");
        value["fallback_reason"] = json!("no attended host authority; use the adopted model");
        HostModelBinding::parse(&value, Some("anthropic/claude-opus-5"))
            .expect("spaces are valid in a bounded fallback explanation");
        value["fallback_reason"] = json!("line\n break");
        assert!(HostModelBinding::parse(&value, Some("anthropic/claude-opus-5")).is_err());
    }

    #[test]
    fn runtime_event_validation_can_recheck_shape_without_rebinding_company_state() {
        let value = binding(SOURCE_COMPANY_ADOPTED_FALLBACK, "anthropic");
        let parsed: HostModelBinding = serde_json::from_value(value).unwrap();
        parsed.validate_for_event().unwrap();
    }

    #[test]
    fn adopted_fallback_can_receipt_a_requested_model_distinct_from_effective_model() {
        let mut value = binding(SOURCE_COMPANY_ADOPTED_FALLBACK, "ollama");
        value["model"] = json!("openrouter/requested");
        value["requested_model"] = json!("openrouter/requested");
        value["effective_model"] = json!("ollama/qwen2.5:1.5b");
        value["attestation"]["reference"] = json!("company_active_model:ollama/qwen2.5:1.5b");
        let parsed = HostModelBinding::parse(&value, Some("ollama/qwen2.5:1.5b"))
            .expect("explicit fallback request is representable");
        assert_eq!(
            parsed.requested_model.as_deref(),
            Some("openrouter/requested")
        );
        assert_eq!(parsed.effective_model, "ollama/qwen2.5:1.5b");

        value["source"] = json!(SOURCE_CLAUDE_HOST);
        value["attestation"]["authority"] = json!("claude");
        value["provider"] = json!("claude");
        value["fallback_policy"] = json!("deny");
        value["fallback_reason"] = Value::Null;
        assert!(HostModelBinding::parse(&value, None).is_err());
    }

    #[test]
    fn requested_model_cannot_disagree_with_model() {
        let mut value = binding(SOURCE_CLAUDE_HOST, "claude");
        value["requested_model"] = json!("claude-opus-5");
        value["model"] = json!("claude-sonnet-5");
        assert!(HostModelBinding::parse(&value, None).is_err());
    }

    #[test]
    fn host_selected_constructor_preserves_zeron_inference_provider() {
        let binding = HostModelBinding::host_selected(
            SOURCE_ZERON_SELECTED,
            "openrouter",
            "openrouter/qwen3-coder",
            "zeron-run:test",
        )
        .unwrap();
        assert_eq!(binding.provider, "openrouter");
        assert_eq!(binding.attestation.authority, "zeron");
        assert_eq!(binding.fallback_policy, "deny");
    }

    #[test]
    fn terminal_selection_is_bound_to_the_company_os_terminal_lane() {
        let binding = HostModelBinding::host_selected(
            SOURCE_TERMINAL_SELECTED,
            "omp",
            "openai-codex/gpt-5.5",
            "companyos-terminal:run-1",
        )
        .unwrap();
        assert_eq!(binding.attestation.authority, "companyos_terminal");
        assert!(binding_matches_run(
            &binding,
            "companyos-terminal",
            &json!({})
        ));
        for other in [
            "omp",
            "zeron-desktop",
            "companyos_terminal",
            "operator-chat",
        ] {
            assert!(!binding_matches_run(&binding, other, &json!({})), "{other}");
        }
        let mut wrong_authority = serde_json::to_value(&binding).unwrap();
        wrong_authority["attestation"]["authority"] = json!("zeron");
        assert!(HostModelBinding::parse(&wrong_authority, None).is_err());
        let mut unknown_provider = serde_json::to_value(&binding).unwrap();
        unknown_provider["provider"] = json!("unknown-adapter");
        assert!(HostModelBinding::parse(&unknown_provider, None).is_err());
    }

    #[test]
    fn configured_transports_keep_the_adopted_identifier_intact() {
        let qualified = "Qwen/Qwen2.5-7B-Instruct";
        let gguf = format!("company/gguf-{}", "a".repeat(64));
        for (model, order, provider) in [
            (gguf.as_str(), "openrouter", "openrouter"),
            (qualified, "ollama", "ollama"),
            (qualified, " VLLM, ", "vllm"),
            (qualified, "vllm", "vllm"),
            (qualified, "sglang", "sglang"),
            (qualified, "nemotron_sglang", "sglang"),
            (qualified, "openrouter", "openrouter"),
            ("openai/gpt-oss-120b:free", "openrouter", "openrouter"),
            ("qwen2.5", "ollama", "ollama"),
            ("gpt-4.1", "openrouter", "openrouter"),
            ("vllm/Qwen2.5", "vllm,ollama", "vllm"),
            ("qwen3:cloud", "ollama,openrouter", "ollama"),
        ] {
            let binding = HostModelBinding::adopted_for_order(model, order).unwrap();
            assert_eq!(binding.provider, provider);
            assert_eq!(binding.effective_model, model);
        }
    }

    #[test]
    fn fresh_admission_denies_a_provider_substitution_for_the_same_model() {
        let model = "company/gguf-immutable";
        let mut binding = HostModelBinding::company_adopted_fallback(model).unwrap();
        binding.provider = "other".to_owned();
        assert!(HostModelBinding::parse(&json!(binding), Some(model)).is_err());
        // Historical events validate their own shape without consulting today's deployment.
        binding.validate_for_event().unwrap();
    }

    #[test]
    fn adopted_hosted_models_bind_the_transport_provider_and_preserve_model_id() {
        for model in [
            "qwen/qwen3.8-27b:free",
            "anthropic/claude-sonnet-5",
            "openai/gpt-5",
            "gpt-5",
        ] {
            let binding = HostModelBinding::company_adopted_fallback(model).unwrap();
            assert_eq!(
                binding.provider, "openrouter",
                "hosted model {model} must match the executing transport"
            );
            assert_eq!(binding.effective_model, model);
            assert_eq!(binding.model, model);
        }
        for (model, provider) in [
            ("ollama/qwen2.5:1.5b", "ollama"),
            ("local/qwen2.5:1.5b", "ollama"),
            ("qwen2.5:1.5b", "ollama"),
        ] {
            let binding = HostModelBinding::company_adopted_fallback(model).unwrap();
            assert_eq!(binding.provider, provider, "local lane changed for {model}");
            assert_eq!(binding.effective_model, model);
        }
    }

    /// Regression: `-cloud`/`:cloud` tags were receipted as `openrouter`, so
    /// a company-adopted `qwen3-coder:480b-cloud` was sent to OpenRouter, which
    /// has no such id (its slugs are `qwen/qwen3-coder`), and every call
    /// failed. The local Ollama daemon serves these tags, including
    /// vendor-named ones the prefix guesses would otherwise claim.
    #[test]
    fn adopted_ollama_cloud_tags_are_receipted_as_the_ollama_daemon() {
        for tag in [
            "qwen3-coder:480b-cloud",
            "kimi-k2.6:cloud",
            "gpt-oss:120b-cloud",
        ] {
            let binding = HostModelBinding::company_adopted_fallback(tag)
                .expect("cloud tag fallback should be representable");
            assert_eq!(
                binding.provider, "ollama",
                "{tag} is served by the Ollama daemon"
            );
            assert_eq!(binding.effective_model, tag);
        }
        let free =
            HostModelBinding::company_adopted_fallback("nemotron-3-super-120b-a12b:free").unwrap();
        assert_eq!(
            free.provider, "openrouter",
            ":free is an OpenRouter-only tier"
        );
    }

    #[test]
    fn zeron_provider_allowlist_covers_broker_adapter_and_inference_lanes() {
        for provider in [
            "anthropic",
            "google",
            "gemini",
            "ollama",
            "openai",
            "openrouter",
            "claude",
            "claude-code",
            "codex",
            "pi",
            "omp",
            "subs",
            "subscription",
            "local",
        ] {
            assert!(is_admitted_zeron_provider(provider), "{provider}");
        }
        assert!(!is_admitted_zeron_provider("unknown-adapter"));
        assert!(is_admitted_zeron_provider("claude-code"));
        assert!(is_admitted_zeron_provider("codex"));
        assert!(is_admitted_zeron_provider("claude"));
        let mut unknown = binding(SOURCE_ZERON_SELECTED, "unknown-adapter");
        unknown["provider"] = json!("unknown-adapter");
        assert!(HostModelBinding::parse(&unknown, None).is_err());
    }

    #[test]
    fn provider_observation_must_match_immutable_effective_model() {
        let binding = HostModelBinding::host_selected(
            SOURCE_CLAUDE_HOST,
            "claude",
            "claude-opus-5",
            "sha256:observed-model",
        )
        .unwrap();
        binding
            .validate_observed_model("claude-opus-5")
            .expect("matching provider model");
        let error = binding
            .validate_observed_model("claude-sonnet-5")
            .expect_err("provider substitution must fail closed");
        assert!(error.contains("contradicting bound effective_model"));
    }

    #[test]
    fn binding_matches_the_attended_run_host_and_zeron_provider_lane() {
        let codex = HostModelBinding::host_selected(
            SOURCE_CODEX_HOST,
            "codex",
            "gpt-5-codex",
            "sha256:codex",
        )
        .unwrap();
        assert!(binding_matches_run(&codex, "codex_harness", &json!({})));
        assert!(!binding_matches_run(&codex, "claude_harness", &json!({})));

        let local = HostModelBinding::host_selected(
            SOURCE_ZERON_SELECTED,
            "local",
            "qwen2.5:1.5b",
            "sha256:zeron",
        )
        .unwrap();
        assert!(binding_matches_run(&local, "local", &json!({})));
        assert!(binding_matches_run(&local, "zeron_desktop", &json!({})));
        assert!(binding_matches_run(&local, "zeron-desktop", &json!({})));
        assert!(!binding_matches_run(&local, "openrouter", &json!({})));
    }

    #[test]
    fn company_fallback_matches_only_unattended_execution_modes() {
        let fallback = HostModelBinding::company_adopted_fallback("qwen2.5:1.5b").unwrap();
        assert!(binding_matches_run(
            &fallback,
            "hsm",
            &json!({"execution_mode":"worker"})
        ));
        assert!(binding_matches_run(
            &fallback,
            "operator-chat",
            &json!({"execution_mode":"unattended"})
        ));
        assert!(!binding_matches_run(
            &fallback,
            "hsm",
            &json!({"execution_mode":"llm_simulated"})
        ));
    }

    #[test]
    fn spend_degraded_keeps_the_adopted_model_as_requested_and_routes_the_rung() {
        let adopted =
            HostModelBinding::company_adopted_fallback("anthropic/claude-opus-5").unwrap();
        let degraded = adopted
            .spend_degraded("qwen3:8b", "spend_degradation: test")
            .unwrap();
        assert_eq!(degraded.model, "anthropic/claude-opus-5");
        assert_eq!(
            degraded.requested_model.as_deref(),
            Some("anthropic/claude-opus-5")
        );
        assert_eq!(degraded.effective_model, "qwen3:8b");
        assert_eq!(
            degraded.provider, "ollama",
            "the rung's transport is routed"
        );
        assert_eq!(degraded.source, SOURCE_COMPANY_ADOPTED_FALLBACK);
        assert_eq!(
            degraded.fallback_reason.as_deref(),
            Some("spend_degradation: test")
        );
        degraded.validate_for_event().unwrap();
        assert!(
            degraded.validate(Some("anthropic/claude-opus-5")).is_err(),
            "a degraded binding is never valid as an admission snapshot"
        );
    }

    #[test]
    fn spend_degraded_twice_still_names_the_original_adopted_model() {
        let adopted =
            HostModelBinding::company_adopted_fallback("anthropic/claude-opus-5").unwrap();
        let mid = adopted
            .spend_degraded("anthropic/claude-sonnet-5", "spend_degradation: one")
            .unwrap();
        let local = mid
            .spend_degraded("qwen3:8b", "spend_degradation: two")
            .unwrap();
        assert_eq!(local.model, "anthropic/claude-opus-5");
        assert_eq!(local.effective_model, "qwen3:8b");
        local.validate_for_event().unwrap();
    }

    #[test]
    fn attended_host_bindings_refuse_spend_degradation() {
        let attended = HostModelBinding::host_selected(
            SOURCE_ZERON_SELECTED,
            "openrouter",
            "anthropic/claude-opus-5",
            "zeron:test",
        )
        .unwrap();
        let error = attended
            .spend_degraded("qwen3:8b", "spend_degradation: test")
            .unwrap_err();
        assert!(error.contains("denies model fallback"), "{error}");
    }
}
