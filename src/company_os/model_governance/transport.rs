use super::super::host_model_binding::HostModelBinding;
use crate::llm::client::{openrouter_endpoint, LlmProvider};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::{types::Json, PgPool};
use uuid::Uuid;

/// OpenAI-compatible local servers have their own tokens. Never substitute
/// the hosted platform or tenant credential for one of these.
#[derive(Clone)]
pub(crate) struct LocalServer {
    pub base_url: String,
    pub api_key: String,
}

pub(crate) fn local_server(provider: &str) -> Option<LocalServer> {
    let (_, api_key, base_url) = match provider {
        "vllm" => LlmProvider::try_vllm()?,
        "sglang" => LlmProvider::try_sglang()?,
        _ => return None,
    };
    Some(LocalServer { base_url, api_key })
}

pub(crate) fn ollama_endpoint() -> String {
    let base = std::env::var("OLLAMA_URL").unwrap_or_else(|_| "http://localhost:11434".into());
    format!("{}/v1", base.trim_end_matches('/'))
}

/// Store no endpoint URLs or secrets in the company ledger. The full model
/// identifier includes the artifact digest for content-addressed models.
pub(super) fn snapshot(binding: &HostModelBinding) -> Result<Value, String> {
    let order = std::env::var("HSM_LLM_PROVIDER_ORDER").unwrap_or_default();
    let mut lanes = order
        .split(',')
        .map(str::trim)
        .filter(|lane| !lane.is_empty())
        .peekable();
    if lanes.peek().is_some()
        && !lanes.any(|lane| {
            lane.eq_ignore_ascii_case(&binding.provider)
                || (binding.provider == "sglang" && lane.eq_ignore_ascii_case("nemotron_sglang"))
        })
    {
        return Err("adopted provider is not enabled by HSM_LLM_PROVIDER_ORDER".into());
    }
    let boundary = company_os_core::credential_boundary::CredentialBoundaryConfig::from_env()
        .map_err(|error| error.to_string())?;
    let endpoint = match binding.provider.as_str() {
        "openrouter" if boundary.is_enforced() => {
            company_os_core::credential_boundary::OPENROUTER_GATEWAY_URL.to_owned()
        }
        _ if boundary.is_enforced() => {
            return Err("credential boundary requires the OpenRouter gateway".into())
        }
        "openrouter" => openrouter_endpoint()?,
        "ollama" => ollama_endpoint(),
        provider => {
            local_server(provider)
                .ok_or_else(|| format!("adopted transport {provider} is not configured"))?
                .base_url
        }
    };
    Ok(json!({
        "provider": binding.provider,
        "model": binding.effective_model,
        "endpoint_sha256": format!("{:x}", Sha256::digest(endpoint.trim_end_matches('/').as_bytes())),
    }))
}

#[derive(sqlx::FromRow)]
pub(crate) struct Adoption {
    pub model_id: String,
    pub adopted_by: String,
    pub forced: bool,
    adopted_transport: Option<Json<Value>>,
}

impl Adoption {
    pub fn binding(&self) -> Result<HostModelBinding, String> {
        let binding = HostModelBinding::company_adopted_fallback(&self.model_id)?;
        check_pin(&binding, self.adopted_transport.as_ref())?;
        Ok(binding)
    }
}

fn check_pin(binding: &HostModelBinding, pin: Option<&Json<Value>>) -> Result<(), String> {
    // Pre-migration verdicts have no transport evidence. Preserve the
    // legacy resolver until a human adopts a new, pinned revision.
    if let Some(Json(expected)) = pin {
        if snapshot(binding)? != *expected {
            return Err("adopted model transport changed; review and re-adopt the model".into());
        }
    }
    Ok(())
}

pub(crate) async fn load(pool: &PgPool, company: Uuid) -> Result<Option<Adoption>, sqlx::Error> {
    sqlx::query_as(
        r#"SELECT a.model_id, COALESCE(a.adopted_by,'') AS adopted_by, a.forced,
                  v.adopted_transport
           FROM company_active_model a
           LEFT JOIN model_parity_verdicts v
             ON v.company_id = a.company_id AND v.id = a.parity_verdict_id
           WHERE a.company_id = $1"#,
    )
    .bind(company)
    .fetch_optional(pool)
    .await
}

/// An attended run has independent host authority. Only recheck runs which
/// actually sealed the company's adoption as their source of authority.
pub(crate) async fn verify_run(pool: &PgPool, company: Uuid, run: Uuid) -> Result<(), String> {
    let row = sqlx::query_as::<_, (Json<Value>, Option<String>, Option<Json<Value>>)>(
        r#"SELECT r.meta->'host_model_binding', a.model_id, v.adopted_transport
           FROM agent_runs r
           LEFT JOIN company_active_model a ON a.company_id = r.company_id
           LEFT JOIN model_parity_verdicts v
             ON v.company_id = a.company_id AND v.id = a.parity_verdict_id
           WHERE r.company_id = $1 AND r.id = $2
             AND r.meta #>> '{host_model_binding,source}' = $3"#,
    )
    .bind(company)
    .bind(run)
    .bind(super::super::host_model_binding::SOURCE_COMPANY_ADOPTED_FALLBACK)
    .fetch_optional(pool)
    .await
    .map_err(|e| e.to_string())?;
    if let Some((Json(raw), model, pin)) = row {
        let binding = HostModelBinding::parse(&raw, model.as_deref())?;
        check_pin(&binding, pin.as_ref())?;
    }
    Ok(())
}
