use std::{path::PathBuf, time::Duration};

use anyhow::{anyhow, bail, Context};
use clap::Parser;
use hsm_agent_cli::{
    acp::{AcpAuthorization, AcpScope},
    run_acp_stdio, AcpServerConfig, HeadlessConfig, ProviderProtocol,
};

/// Persistent ACP stdio adapter for editor hosts.
///
/// The HSM_ACP_VERIFIED_* values are an authenticated-host handoff contract:
/// this process must be launched by the Company OS host after it has verified
/// the principal token. The adapter itself only receives the resulting
/// identity and scopes; it never accepts a bearer token or treats client JSON
/// as authority.
#[derive(Debug, Parser)]
#[command(name = "hsm_acp", about = "HSM Agent Client Protocol stdio adapter")]
struct Args {
    #[arg(long)]
    provider_base_url: String,
    #[arg(long, value_enum, default_value_t = ProviderProtocol::OpenAiCompatible)]
    provider_protocol: ProviderProtocol,
    /// Optional consistency assertion. The authenticated host's
    /// `HSM_ACP_VERIFIED_HOST_MODEL_BINDING` is the only model authority.
    #[arg(long)]
    model: Option<String>,
    /// Environment variable containing the provider bearer token.
    #[arg(long)]
    api_key_env: Option<String>,
    /// Append-only durable provider evidence journal.
    #[arg(long)]
    journal_path: Option<PathBuf>,
    #[arg(long)]
    system_prompt: Option<String>,
    #[arg(long, default_value_t = 120)]
    timeout_seconds: u64,
    #[arg(long, default_value_t = 3)]
    max_attempts: u32,
}

#[derive(Debug, PartialEq, Eq)]
struct ResolvedModelAffinity {
    model: String,
    source: &'static str,
}

fn validate_model_id(model: &str) -> anyhow::Result<&str> {
    let model = model.trim();
    if model.is_empty() || model.eq_ignore_ascii_case("default") {
        bail!("model affinity must resolve to a concrete model identifier");
    }
    if model.len() > 256 || model.chars().any(char::is_whitespace) {
        bail!("model must be at most 256 non-whitespace characters");
    }
    Ok(model)
}

fn parse_host_model_binding(raw: Option<&str>) -> anyhow::Result<Option<serde_json::Value>> {
    let Some(raw) = raw.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    let value: serde_json::Value = serde_json::from_str(raw)
        .map_err(|error| anyhow!("HSM_ACP_VERIFIED_HOST_MODEL_BINDING is invalid JSON: {error}"))?;
    let object = value
        .as_object()
        .ok_or_else(|| anyhow!("host model binding must be a JSON object"))?;
    let required = [
        "schema",
        "provider",
        "model",
        "source",
        "attestation",
        "fallback_policy",
        "effective_model",
    ];
    if required.iter().any(|key| !object.contains_key(*key)) {
        bail!("host model binding is incomplete; required authority fields are missing");
    }
    if object.get("schema").and_then(serde_json::Value::as_str)
        != Some("hsm.company_os.host_model_binding.v1")
    {
        bail!("host model binding schema is unsupported");
    }
    for key in [
        "provider",
        "model",
        "source",
        "fallback_policy",
        "effective_model",
    ] {
        let value = object
            .get(key)
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| anyhow!("host model binding {key} must be a string"))?;
        validate_model_id(value)?;
    }
    let attestation = object
        .get("attestation")
        .and_then(serde_json::Value::as_object)
        .ok_or_else(|| anyhow!("host model binding attestation is missing"))?;
    for key in ["authority", "reference"] {
        let value = attestation
            .get(key)
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| anyhow!("host model binding attestation {key} is missing"))?;
        validate_model_id(value)?;
    }
    let source = object
        .get("source")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    let provider = object
        .get("provider")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    let authority = attestation
        .get("authority")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    let fallback_policy = object
        .get("fallback_policy")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    let fallback_reason = match object.get("fallback_reason") {
        None | Some(serde_json::Value::Null) => None,
        Some(value) => {
            let reason = value
                .as_str()
                .ok_or_else(|| anyhow!("host model binding fallback_reason must be a string"))?
                .trim();
            if reason.is_empty() || reason.len() > 512 || reason.chars().any(char::is_control) {
                bail!("host model binding fallback_reason is invalid");
            }
            Some(reason)
        }
    };
    match source {
        "codex_host" if provider == "codex" && authority == "codex" => {
            if fallback_policy != "deny" || fallback_reason.is_some() {
                bail!("host-selected Codex binding must deny fallback and omit a reason");
            }
        }
        "claude_host" if provider == "claude" && authority == "claude" => {
            if fallback_policy != "deny" || fallback_reason.is_some() {
                bail!("host-selected Claude binding must deny fallback and omit a reason");
            }
        }
        "zeron_selected" if authority == "zeron" => {
            const ZERON_PROVIDERS: [&str; 14] = [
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
            ];
            if !ZERON_PROVIDERS.contains(&provider) {
                bail!("Zeron binding provider is not an admitted lane");
            }
            if fallback_policy != "deny" || fallback_reason.is_some() {
                bail!("host-selected Zeron binding must deny fallback and omit a reason");
            }
        }
        "company_adopted_fallback" if authority == "company_os" => {
            if fallback_policy != "company_adopted" || fallback_reason.is_none() {
                bail!("Company-adopted binding requires a fallback policy and reason");
            }
        }
        _ => bail!("host model binding source, provider, or attestation contradicts"),
    }
    let model = object
        .get("model")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| anyhow!("host model binding model is missing"))?;
    let effective_model = object
        .get("effective_model")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| anyhow!("host model binding effective_model is missing"))?;
    let requested_model = match object.get("requested_model") {
        None | Some(serde_json::Value::Null) => None,
        Some(value) => Some(
            value
                .as_str()
                .ok_or_else(|| anyhow!("host model binding requested_model must be a string"))?,
        ),
    };
    if model != effective_model
        && !(source == "company_adopted_fallback" && requested_model == Some(model))
    {
        bail!("host model binding model/effective_model contradict");
    }
    if let Some(requested_model) = requested_model {
        if requested_model != model {
            bail!("host model binding requested_model contradicts model");
        }
    }
    Ok(Some(value))
}

fn resolve_bound_model_affinity(
    explicit_model: Option<&str>,
    host_attested_model: Option<&str>,
    binding: &serde_json::Value,
) -> anyhow::Result<ResolvedModelAffinity> {
    let bound_model = binding
        .get("effective_model")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| anyhow!("host model binding effective_model is missing"))?;
    let bound_model = validate_model_id(bound_model)?.to_owned();
    for (label, candidate) in [
        ("--model", explicit_model),
        ("HSM_ACP_VERIFIED_MODEL", host_attested_model),
    ] {
        if let Some(candidate) = candidate {
            let candidate = validate_model_id(candidate)?;
            if candidate != bound_model {
                bail!("{label} contradicts the authenticated host model binding");
            }
        }
    }
    Ok(ResolvedModelAffinity {
        model: bound_model,
        source: "host_binding",
    })
}

fn host_authorization() -> anyhow::Result<AcpAuthorization> {
    const REQUIRED: [&str; 3] = [
        "HSM_ACP_VERIFIED_COMPANY_ID",
        "HSM_ACP_VERIFIED_PRINCIPAL",
        "HSM_ACP_VERIFIED_SCOPES",
    ];
    let missing = REQUIRED
        .iter()
        .filter(|name| std::env::var(name).map_or(true, |value| value.trim().is_empty()))
        .copied()
        .collect::<Vec<_>>();
    if missing.len() == REQUIRED.len() {
        return Ok(AcpAuthorization::deny_all());
    }
    if !missing.is_empty() {
        bail!(
            "Company OS received an incomplete authorization handoff; the authenticated host must provide all of {} together (missing {})",
            REQUIRED.join(", "),
            missing.join(", "),
        );
    }
    let company_id = std::env::var("HSM_ACP_VERIFIED_COMPANY_ID")?;
    let principal = std::env::var("HSM_ACP_VERIFIED_PRINCIPAL")?;
    let raw_scopes = std::env::var("HSM_ACP_VERIFIED_SCOPES")?;
    let mut scopes = Vec::new();
    for scope in raw_scopes
        .split(',')
        .map(str::trim)
        .filter(|scope| !scope.is_empty())
    {
        scopes.push(match scope {
            "company_os:tasks" => AcpScope::Tasks,
            "company_os:tools" => AcpScope::Tools,
            "company_os:workspace_files" => AcpScope::WorkspaceFiles,
            other => return Err(anyhow!("unsupported ACP scope {other:?}")),
        });
    }
    AcpAuthorization::verified(company_id, principal, scopes).map_err(anyhow::Error::msg)
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    let authorization = host_authorization()?;
    let host_attested_model = std::env::var("HSM_ACP_VERIFIED_MODEL").ok();
    let host_model_binding = parse_host_model_binding(
        std::env::var("HSM_ACP_VERIFIED_HOST_MODEL_BINDING")
            .ok()
            .as_deref(),
    )?
    .ok_or_else(|| {
        anyhow!(
            "HSM_ACP_VERIFIED_HOST_MODEL_BINDING is required; raw --model or environment model names are not authority"
        )
    })?;
    let model_affinity = resolve_bound_model_affinity(
        args.model.as_deref(),
        host_attested_model.as_deref(),
        &host_model_binding,
    )?;
    let api_key = match args.api_key_env {
        Some(name) => Some(
            std::env::var(&name)
                .with_context(|| format!("API key environment variable {name:?} is unset"))?,
        ),
        None => None,
    };
    let config = AcpServerConfig {
        runtime: HeadlessConfig {
            provider_protocol: args.provider_protocol,
            provider_base_url: args.provider_base_url,
            api_key,
            model: model_affinity.model,
            request_timeout: Duration::from_secs(args.timeout_seconds.max(1)),
            max_attempts: args.max_attempts,
            system_prompt: args.system_prompt,
            journal_path: args.journal_path,
            host_model_binding: Some(host_model_binding),
        },
        authorization,
        agent_name: "hsm-agent".to_owned(),
        agent_version: env!("CARGO_PKG_VERSION").to_owned(),
    };
    let reader = tokio::io::BufReader::new(tokio::io::stdin());
    let writer = tokio::io::stdout();
    run_acp_stdio(config, reader, writer).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_binding_json_is_required_to_be_a_complete_non_secret_snapshot() {
        let binding = serde_json::json!({
            "schema": "hsm.company_os.host_model_binding.v1",
            "provider": "claude",
            "model": "claude-opus-5",
            "source": "claude_host",
            "attestation": {"authority": "claude", "reference": "sha256:acp"},
            "fallback_policy": "deny",
            "requested_model": "claude-opus-5",
            "effective_model": "claude-opus-5"
        });
        let parsed = parse_host_model_binding(Some(&binding.to_string()))
            .expect("valid binding")
            .expect("binding present");
        assert_eq!(parsed["effective_model"], "claude-opus-5");
        assert!(parse_host_model_binding(Some(
            r#"{"schema":"hsm.company_os.host_model_binding.v1"}"#
        ))
        .is_err());
    }

    #[test]
    fn bound_model_is_authority_and_explicit_values_are_only_assertions() {
        let binding = serde_json::json!({
            "schema": "hsm.company_os.host_model_binding.v1",
            "provider": "codex",
            "model": "gpt-5-codex",
            "source": "codex_host",
            "attestation": {"authority": "codex", "reference": "sha256:acp"},
            "fallback_policy": "deny",
            "requested_model": "gpt-5-codex",
            "effective_model": "gpt-5-codex"
        });
        let affinity =
            resolve_bound_model_affinity(Some("gpt-5-codex"), Some("gpt-5-codex"), &binding)
                .expect("matching assertions should pass");
        assert_eq!(affinity.model, "gpt-5-codex");
        assert_eq!(affinity.source, "host_binding");
        assert!(resolve_bound_model_affinity(Some("other"), None, &binding).is_err());
    }

    #[test]
    fn missing_binding_cannot_be_replaced_by_an_explicit_model() {
        let error = parse_host_model_binding(None)
            .expect("missing binding is a valid parse result")
            .ok_or_else(|| anyhow!("binding required"))
            .expect_err("ACP must fail closed without host authority");
        assert!(error.to_string().contains("binding required"));
    }
}
