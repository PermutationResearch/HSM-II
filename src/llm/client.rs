//! Production LLM Client with Multi-Provider Support
//!
//! Supports OpenAI, OpenRouter (OpenAI-compatible), SGLang (OpenAI-compatible), vLLM (OpenAI-compatible), xAI (OpenAI-compatible), Gemini (OpenAI-compatible), Anthropic, and Ollama with automatic failover,
//! retry logic, and comprehensive observability.
//!
//! **Provider order (fallback chain):** set `HSM_LLM_PROVIDER_ORDER` to a comma-separated
//! list: `openai`, `openrouter`, `opencode`, `sglang`, `vllm`, `xai`, `gemini`, `anthropic`, `ollama` (case-insensitive). Example:
//! `HSM_LLM_PROVIDER_ORDER=ollama,openai` tries local Ollama first, then OpenAI. When unset,
//! available cloud providers are tried first, then Ollama (always included by default).
//! `HSM_LLM_PROVIDER_REVERSION=next_request|sticky` makes fallback reversion explicit.
//! `HSM_LLM_PROVIDER_MAX_CONCURRENCY` and `HSM_LLM_PROVIDER_CONCURRENCY=provider=limit,...`
//! bound in-process calls per provider. Streaming waits for a semantic first event and then
//! enforces an event-to-event idle watchdog before accepting continued output.

use anyhow::{anyhow, Result};
use company_os_core::step_policy::RetryPolicy;
use futures_util::{Stream, StreamExt};
use reqwest::{redirect::Policy as RedirectPolicy, Client, Response};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::pin::Pin;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::time::sleep;
use tracing::{debug, error, info, instrument, warn};

use super::provider_guardrails::{
    prepend_and_watch_idle, wait_for_first_event, ProviderGuardrailConfig, StreamWatchdogPolicy,
};
use hsm_agent_transport::ProviderRouter;

pub(super) const MAX_LLM_RESPONSE_BYTES: usize = 8 * 1024 * 1024;

type LlmEventStream =
    Pin<Box<dyn Stream<Item = anyhow::Result<crate::llm::streaming::LlmStreamEvent>> + Send>>;

/// Hold the distributed permit for the full stream and charge the one durable
/// Company OS run budget exactly when a normalized terminal event makes usage
/// authoritative. A consumer that abandons the stream still releases capacity
/// through the lease's fenced `Drop`; incomplete streams do not invent usage.
fn meter_company_stream(
    mut stream: LlmEventStream,
    lease: Option<crate::company_os::model_gateway::ActiveProviderCapacityLease>,
    started_at: Instant,
) -> LlmEventStream {
    Box::pin(async_stream::try_stream! {
        let mut lease = lease;
        while let Some(item) = stream.next().await {
            let event = item?;
            if let crate::llm::streaming::LlmStreamEvent::Done { usage, .. } = &event {
                if let Some(active_lease) = lease.take() {
                    let total_tokens = usage
                        .as_ref()
                        .map(|value| value.total_tokens)
                        .unwrap_or_default();
                    let budget_result =
                        crate::company_os::model_gateway::charge_active_provider_response_budget(
                            &active_lease.response_budget_key(),
                            total_tokens,
                            started_at.elapsed().as_millis() as u64,
                            None,
                        )
                        .await;
                    let release_result = active_lease.release().await;
                    budget_result.map_err(anyhow::Error::msg)?;
                    release_result.map_err(anyhow::Error::msg)?;
                }
            }
            yield event;
        }
    })
}

/// HTTP error from a provider response (used for retry / failover policy).
#[derive(Debug)]
struct LlmHttpError {
    status: u16,
    body: String,
    /// Parsed `Retry-After` response header, when the provider sent one.
    retry_after_ms: Option<u64>,
}

/// Provider-requested minimum wait from a `Retry-After` header, accepting the
/// delta-seconds and HTTP-date forms. Capping is the caller's policy.
fn retry_after_ms_from_headers(headers: &reqwest::header::HeaderMap) -> Option<u64> {
    let raw = headers
        .get(reqwest::header::RETRY_AFTER)?
        .to_str()
        .ok()?
        .trim();
    if let Ok(secs) = raw.parse::<f64>() {
        if secs.is_finite() && secs >= 0.0 {
            return Some((secs * 1000.0) as u64);
        }
        return None;
    }
    let when = chrono::DateTime::parse_from_rfc2822(raw).ok()?;
    let delta_ms = when.timestamp_millis() - chrono::Utc::now().timestamp_millis();
    Some(delta_ms.max(0) as u64)
}

/// Ceiling for honoring provider `Retry-After` hints so a hostile or
/// misconfigured header cannot stall the retry loop.
const RETRY_AFTER_CAP_MS: u64 = 60_000;

/// Next retry delay: exponential backoff floored by the provider's
/// (capped) `Retry-After` hint.
fn effective_retry_delay(backoff_ms: u64, retry_after_ms: Option<u64>, max_delay_ms: u64) -> u64 {
    backoff_ms
        .max(retry_after_ms.unwrap_or(0).min(RETRY_AFTER_CAP_MS))
        .min(max_delay_ms)
}

/// Spread a retry delay over `[delay * 0.5, delay * 1.5)` so callers that
/// failed together (one provider incident hits every in-flight request at
/// once) do not retry together. A server-requested `Retry-After` is still
/// honoured as a floor by `effective_retry_delay`; the jitter is applied on
/// top of the computed delay and stays within the caller's cap.
fn jittered_retry_delay(delay_ms: u64, max_delay_ms: u64) -> u64 {
    if delay_ms == 0 {
        return 0;
    }
    use rand::Rng as _;
    let factor: f64 = rand::thread_rng().gen_range(0.5..1.5);
    ((delay_ms as f64 * factor) as u64).clamp(1, max_delay_ms.max(1))
}

impl std::fmt::Display for LlmHttpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "HTTP {}: {}", self.status, self.body)
    }
}

impl std::error::Error for LlmHttpError {}

impl LlmHttpError {
    fn is_client_error(&self) -> bool {
        (400..500).contains(&self.status)
    }
}

fn root_http_err(e: &anyhow::Error) -> Option<&LlmHttpError> {
    e.downcast_ref::<LlmHttpError>()
        .or_else(|| e.chain().find_map(|c| c.downcast_ref::<LlmHttpError>()))
}

fn env_truthy_llm(name: &str) -> bool {
    std::env::var(name)
        .map(|v| {
            matches!(
                v.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        })
        .unwrap_or(false)
}

const REPUTATION_INSPECT_MAX_CHARS: usize = 4_000;

fn sensitive_external_model_text(request: &LlmRequest) -> Option<String> {
    if !env_truthy_llm("HSM_REPUTATION_INSPECT_SENSITIVE") {
        return None;
    }
    let mut bounded = String::new();
    for message in &request.messages {
        if message.external_source.is_none() || message.role.eq_ignore_ascii_case("system") {
            continue;
        }
        let remaining = REPUTATION_INSPECT_MAX_CHARS.saturating_sub(bounded.chars().count());
        if remaining == 0 {
            break;
        }
        if !bounded.is_empty() {
            bounded.push('\n');
        }
        bounded.extend(message.content.chars().take(remaining));
    }
    (!bounded.is_empty()).then(|| crate::harness::redact_secrets(&bounded))
}

async fn observe_sensitive_external_model_request(client: &Client, request: &LlmRequest) {
    let Some(prompt) = sensitive_external_model_text(request) else {
        return;
    };
    let api_key = match std::env::var("HSM_REPUTATION_API_KEY") {
        Ok(value) if !value.trim().is_empty() => value,
        _ => return,
    };
    let base = std::env::var("HSM_REPUTATION_API_URL")
        .or_else(|_| std::env::var("HSM_SENTINEL_REPUTATION_URL"))
        .unwrap_or_else(|_| "http://127.0.0.1:8091".into());
    match client
        .post(format!("{}/inspect", base.trim_end_matches('/')))
        .header("x-api-key", api_key)
        .json(&json!({
            "prompt": prompt,
            "routePath": "/company-os/external-model",
            "method": "POST",
            "mode": "observe",
            "shadowMode": true
        }))
        .send()
        .await
    {
        Ok(response) => {
            let status = response.status();
            let metadata = response.json::<Value>().await.ok();
            info!(
                target: "hsm_reputation",
                http_status = status.as_u16(),
                receipt_id = metadata.as_ref()
                    .and_then(|value| value.pointer("/receipt/receiptId"))
                    .and_then(|value| value.as_str())
                    .unwrap_or("unavailable"),
                would_have_blocked = metadata.as_ref()
                    .and_then(|value| value.get("wouldHaveBlocked"))
                    .and_then(|value| value.as_bool())
                    .unwrap_or(false),
                "sensitive external-model request observed"
            );
        }
        Err(error) => {
            warn!(target: "hsm_reputation", %error, "sensitive model inspection unavailable")
        }
    }
}

/// When `HSM_ANTHROPIC_EAGER_TOOL_STREAMING=1`, set `eager_input_streaming: true` on each entry in `body["tools"]`.
/// No-op if `tools` is absent (Hermes-style string prompts do not populate it yet).
fn apply_anthropic_eager_tool_streaming(body: &mut Value) {
    if !env_truthy_llm("HSM_ANTHROPIC_EAGER_TOOL_STREAMING") {
        return;
    }
    let Some(tools) = body.get_mut("tools").and_then(|t| t.as_array_mut()) else {
        return;
    };
    for tool in tools {
        if let Some(obj) = tool.as_object_mut() {
            obj.insert("eager_input_streaming".into(), json!(true));
        }
    }
}

/// One configured upstream. OpenCode uses a local executable as its endpoint.
#[derive(Clone, Debug)]
struct ProviderSlot {
    /// Human-readable provider label for routing and receipts.
    label: &'static str,
    transport: LlmProvider,
    api_key: String,
    base_url: String,
}

impl ProviderSlot {
    fn serves_model(&self, model: &str) -> bool {
        let free = model.trim() == crate::model_config::OPENCODE_FREE_MODEL;
        (self.transport == LlmProvider::OpenCode) == free
    }
}

/// Redacted provider composition used by the Company OS runtime projector.
///
/// This intentionally derives from the same slot resolver that `LlmClient::new`
/// uses.  Keeping the projection beside that resolver prevents the inspection
/// command from growing a second provider-order implementation that can drift
/// from the runtime which actually boots.
pub(crate) fn canonical_provider_composition() -> Vec<Value> {
    let slots = LlmProvider::slots_from_env();
    let guardrails = ProviderGuardrailConfig::from_env();
    let retry = crate::llm::policy::retry_config_from_env();
    let governed_provider = GovernedModelPolicy::from_environment()
        .ok()
        .flatten()
        .map(|policy| policy.provider);
    let default_model = std::env::var("DEFAULT_LLM_MODEL").unwrap_or_else(|_| {
        crate::model_config::resolve_model_from_env(crate::model_config::defaults::REMOTE_CHAT)
    });

    slots
        .into_iter()
        .enumerate()
        .map(|(order, slot)| {
            let effective = governed_provider
                .as_deref()
                .is_none_or(|provider| provider == slot.label);
            let provider_guardrails = match &guardrails {
                Ok(config) => json!({
                    "status": "valid",
                    "reversion_policy": config.route.reversion,
                    "max_concurrency": config.max_concurrency_for(slot.label),
                    "stream_first_event_timeout_ms": config.stream.first_event_timeout.as_millis(),
                    "stream_idle_timeout_ms": config.stream.idle_event_timeout.as_millis(),
                    "retry_max_attempts": if slot.transport == LlmProvider::OpenCode { 1 } else { retry.max_retries.saturating_add(1) },
                    "retry_max_delay_ms": retry.max_delay_ms,
                    "source": "deployment configuration",
                }),
                Err(error) => json!({
                    "status": "invalid",
                    "error": error.to_string(),
                    "source": "deployment configuration",
                }),
            };
            json!({
                "order": order,
                "id": slot.label,
                "listed": true,
                "configured": true,
                "effective": effective,
                "availability": "configured",
                "credential": if slot.api_key.trim().is_empty() { "none" } else { "<set:redacted>" },
                "endpoint": if slot.transport == LlmProvider::OpenCode { "local CLI".to_string() } else { redact_provider_endpoint(&slot.base_url) },
                "model": if slot.transport == LlmProvider::OpenCode { crate::model_config::OPENCODE_FREE_MODEL } else { &default_model },
                "transport": format!("{:?}", slot.transport),
                "guardrails": provider_guardrails,
                "source": "src/llm/client.rs::LlmProvider::slots_from_env",
            })
        })
        .collect()
}

fn redact_provider_endpoint(raw: &str) -> String {
    let value = raw.trim().trim_end_matches('/');
    let lower = value.to_ascii_lowercase();
    if value.contains('@')
        || [
            "key=",
            "token=",
            "secret=",
            "password=",
            "authorization=",
            "bearer=",
        ]
        .iter()
        .any(|marker| lower.contains(marker))
    {
        "<set:redacted>".into()
    } else {
        value.to_owned()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct GovernedModelPolicy {
    provider: String,
    model_id: String,
    model_version: String,
}

impl GovernedModelPolicy {
    fn from_environment() -> Result<Option<Self>> {
        use company_os_core::deployment_profile::CompanyOsDeploymentProfile;

        let profile = CompanyOsDeploymentProfile::from_environment()
            .map_err(|error| anyhow!(error.to_string()))?;
        if profile != CompanyOsDeploymentProfile::GovernedAnalytics {
            return Ok(None);
        }
        let provider = std::env::var("HSM_GOVERNED_ANALYTICS_MODEL_PROVIDER").unwrap_or_default();
        let model_id = std::env::var("HSM_GOVERNED_ANALYTICS_MODEL_ID").unwrap_or_default();
        let model_version =
            std::env::var("HSM_GOVERNED_ANALYTICS_MODEL_VERSION").unwrap_or_default();
        company_os_core::governed_analytics::ApprovedModelSelection {
            provider: &provider,
            model_id: &model_id,
            model_version: &model_version,
        }
        .validate()
        .map_err(|error| anyhow!("invalid Governed Analytics model policy: {error:?}"))?;
        Ok(Some(Self {
            provider: provider.trim().to_string(),
            model_id: model_id.trim().to_string(),
            model_version: model_version.trim().to_string(),
        }))
    }

    fn selection(&self) -> company_os_core::governed_analytics::ApprovedModelSelection<'_> {
        company_os_core::governed_analytics::ApprovedModelSelection {
            provider: &self.provider,
            model_id: &self.model_id,
            model_version: &self.model_version,
        }
    }
}

/// LLM provider types
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LlmProvider {
    OpenCode,
    OpenAi,
    Gemini,
    Anthropic,
    Ollama,
}

/// One endpoint for the worker, gateway, and credential probes. A disagreement
/// must not send a local gateway token to a different upstream.
pub(crate) fn openrouter_endpoint() -> Result<String, String> {
    resolve_openrouter_endpoint(
        std::env::var("OPENROUTER_API_BASE").ok().as_deref(),
        std::env::var("OPENROUTER_BASE_URL").ok().as_deref(),
    )
}

fn resolve_openrouter_endpoint(api: Option<&str>, base: Option<&str>) -> Result<String, String> {
    fn normalize(url: &str) -> &str {
        url.trim().trim_end_matches('/')
    }
    let api = api.map(normalize).filter(|s| !s.is_empty());
    let base = base.map(normalize).filter(|s| !s.is_empty());
    if matches!((api, base), (Some(a), Some(b)) if a != b) {
        return Err("OPENROUTER_API_BASE and OPENROUTER_BASE_URL disagree".into());
    }
    Ok(api
        .or(base)
        .unwrap_or("https://openrouter.ai/api/v1")
        .into())
}

impl LlmProvider {
    fn try_openai() -> Option<(Self, String, String)> {
        let api_key = std::env::var("OPENAI_API_KEY").ok()?;
        let base_url = std::env::var("OPENAI_BASE_URL")
            .unwrap_or_else(|_| "https://api.openai.com/v1".to_string());
        Some((LlmProvider::OpenAi, api_key, base_url))
    }

    fn try_anthropic() -> Option<(Self, String, String)> {
        let api_key = std::env::var("ANTHROPIC_API_KEY").ok()?;
        let base_url = std::env::var("ANTHROPIC_BASE_URL")
            .unwrap_or_else(|_| "https://api.anthropic.com/v1".to_string());
        Some((LlmProvider::Anthropic, api_key, base_url))
    }

    fn try_openrouter() -> Option<(Self, String, String)> {
        let api_key = std::env::var("OPENROUTER_API_KEY").ok()?;
        let base_url = openrouter_endpoint().ok()?;
        // OpenRouter uses OpenAI-compatible chat/completions paths.
        Some((LlmProvider::OpenAi, api_key, base_url))
    }

    fn normalize_openai_compatible_base_url(raw: String) -> String {
        let base = raw.trim().trim_end_matches('/').to_string();
        if base.ends_with("/v1") {
            base
        } else {
            format!("{base}/v1")
        }
    }

    pub(crate) fn try_sglang() -> Option<(Self, String, String)> {
        let configured = std::env::var("HSM_LLM_PROVIDER_ORDER")
            .map(|s| {
                s.split(',').any(|t| {
                    matches!(
                        t.trim().to_ascii_lowercase().as_str(),
                        "sglang" | "nemotron_sglang"
                    )
                })
            })
            .unwrap_or(false)
            || std::env::var("HSM_AGENT_CHAT_PROVIDER")
                .map(|s| {
                    matches!(
                        s.trim().to_ascii_lowercase().as_str(),
                        "sglang" | "nemotron_sglang"
                    )
                })
                .unwrap_or(false)
            || std::env::var("HSM_SGLANG_BASE_URL")
                .map(|s| !s.trim().is_empty())
                .unwrap_or(false)
            || std::env::var("HSM_NEMOTRON_SGLANG_BASE_URL")
                .map(|s| !s.trim().is_empty())
                .unwrap_or(false);
        if !configured {
            return None;
        }
        let api_key =
            std::env::var("HSM_SGLANG_API_KEY").unwrap_or_else(|_| "local-sglang".to_string());
        let raw_base = std::env::var("HSM_SGLANG_BASE_URL")
            .or_else(|_| std::env::var("HSM_NEMOTRON_SGLANG_BASE_URL"))
            .unwrap_or_else(|_| "http://127.0.0.1:30000/v1".to_string());
        Some((
            LlmProvider::OpenAi,
            api_key,
            Self::normalize_openai_compatible_base_url(raw_base),
        ))
    }

    pub(crate) fn try_vllm() -> Option<(Self, String, String)> {
        let configured = std::env::var("HSM_LLM_PROVIDER_ORDER")
            .map(|value| {
                value
                    .split(',')
                    .any(|token| token.trim().eq_ignore_ascii_case("vllm"))
            })
            .unwrap_or(false)
            || std::env::var("HSM_AGENT_CHAT_PROVIDER")
                .map(|value| value.trim().eq_ignore_ascii_case("vllm"))
                .unwrap_or(false)
            || std::env::var("HSM_VLLM_BASE_URL")
                .map(|value| !value.trim().is_empty())
                .unwrap_or(false);
        if !configured {
            return None;
        }
        let api_key =
            std::env::var("HSM_VLLM_API_KEY").unwrap_or_else(|_| "local-vllm".to_string());
        let raw_base = std::env::var("HSM_VLLM_BASE_URL")
            .unwrap_or_else(|_| "http://127.0.0.1:8000/v1".to_string());
        Some((
            LlmProvider::OpenAi,
            api_key,
            Self::normalize_openai_compatible_base_url(raw_base),
        ))
    }

    fn try_xai() -> Option<(Self, String, String)> {
        let api_key = std::env::var("XAI_API_KEY").ok()?;
        let base_url =
            std::env::var("XAI_BASE_URL").unwrap_or_else(|_| "https://api.x.ai/v1".to_string());
        // xAI chat endpoint is OpenAI-compatible.
        Some((LlmProvider::OpenAi, api_key, base_url))
    }

    fn try_gemini() -> Option<(Self, String, String)> {
        let api_key = std::env::var("GEMINI_API_KEY")
            .ok()
            .or_else(|| std::env::var("GOOGLE_API_KEY").ok())?;
        let base_url = std::env::var("GEMINI_BASE_URL").unwrap_or_else(|_| {
            "https://generativelanguage.googleapis.com/v1beta/openai".to_string()
        });
        Some((LlmProvider::Gemini, api_key, base_url))
    }

    fn ollama_endpoint() -> (Self, String, String) {
        let url =
            std::env::var("OLLAMA_URL").unwrap_or_else(|_| "http://localhost:11434".to_string());
        (LlmProvider::Ollama, String::new(), url)
    }

    fn slots_from_env() -> Vec<ProviderSlot> {
        if let Ok(order_str) = std::env::var("HSM_LLM_PROVIDER_ORDER") {
            let tokens: Vec<String> = order_str
                .split(',')
                .map(|s| s.trim().to_lowercase())
                .filter(|s| !s.is_empty())
                .collect();

            if !tokens.is_empty() {
                let mut providers = Vec::new();
                for t in tokens {
                    match t.as_str() {
                        "opencode" => providers.push(ProviderSlot {
                            label: "opencode",
                            transport: Self::OpenCode,
                            api_key: String::new(),
                            base_url: std::env::var("HSM_VENDOR_CLI_OPENCODE_BIN")
                                .unwrap_or_default(),
                        }),
                        "openai" => {
                            if let Some((transport, api_key, base_url)) = Self::try_openai() {
                                providers.push(ProviderSlot {
                                    label: "openai",
                                    transport,
                                    api_key,
                                    base_url,
                                });
                            } else {
                                warn!(
                                    "HSM_LLM_PROVIDER_ORDER lists openai but OPENAI_API_KEY is unset"
                                );
                            }
                        }
                        "openrouter" => {
                            if let Some((transport, api_key, base_url)) = Self::try_openrouter() {
                                providers.push(ProviderSlot {
                                    label: "openrouter",
                                    transport,
                                    api_key,
                                    base_url,
                                });
                            } else {
                                warn!(
                                    "HSM_LLM_PROVIDER_ORDER lists openrouter but OPENROUTER_API_KEY is unset"
                                );
                            }
                        }
                        "sglang" | "nemotron_sglang" => {
                            if let Some((transport, api_key, base_url)) = Self::try_sglang() {
                                providers.push(ProviderSlot {
                                    label: "sglang",
                                    transport,
                                    api_key,
                                    base_url,
                                });
                            } else {
                                warn!(
                                    "HSM_LLM_PROVIDER_ORDER lists sglang but SGLang config could not be resolved"
                                );
                            }
                        }
                        "vllm" => {
                            if let Some((transport, api_key, base_url)) = Self::try_vllm() {
                                providers.push(ProviderSlot {
                                    label: "vllm",
                                    transport,
                                    api_key,
                                    base_url,
                                });
                            } else {
                                warn!(
                                    "HSM_LLM_PROVIDER_ORDER lists vllm but vLLM config could not be resolved"
                                );
                            }
                        }
                        "xai" => {
                            if let Some((transport, api_key, base_url)) = Self::try_xai() {
                                providers.push(ProviderSlot {
                                    label: "xai",
                                    transport,
                                    api_key,
                                    base_url,
                                });
                            } else {
                                warn!("HSM_LLM_PROVIDER_ORDER lists xai but XAI_API_KEY is unset");
                            }
                        }
                        "anthropic" => {
                            if let Some((transport, api_key, base_url)) = Self::try_anthropic() {
                                providers.push(ProviderSlot {
                                    label: "anthropic",
                                    transport,
                                    api_key,
                                    base_url,
                                });
                            } else {
                                warn!(
                                    "HSM_LLM_PROVIDER_ORDER lists anthropic but ANTHROPIC_API_KEY is unset"
                                );
                            }
                        }
                        "gemini" => {
                            if let Some((transport, api_key, base_url)) = Self::try_gemini() {
                                providers.push(ProviderSlot {
                                    label: "gemini",
                                    transport,
                                    api_key,
                                    base_url,
                                });
                            } else {
                                warn!(
                                    "HSM_LLM_PROVIDER_ORDER lists gemini but GEMINI_API_KEY/GOOGLE_API_KEY is unset"
                                );
                            }
                        }
                        "ollama" => {
                            let (transport, api_key, base_url) = Self::ollama_endpoint();
                            providers.push(ProviderSlot {
                                label: "ollama",
                                transport,
                                api_key,
                                base_url,
                            });
                        }
                        _ => warn!(
                            "HSM_LLM_PROVIDER_ORDER: unknown provider {:?}, expected openai|openrouter|opencode|sglang|vllm|xai|gemini|anthropic|ollama",
                            t
                        ),
                    }
                }
                if !providers.is_empty() {
                    return providers;
                }
                warn!("HSM_LLM_PROVIDER_ORDER produced no usable providers; using default order");
            }
        }

        let mut providers = Vec::new();
        if let Some((transport, api_key, base_url)) = Self::try_openai() {
            providers.push(ProviderSlot {
                label: "openai",
                transport,
                api_key,
                base_url,
            });
        }
        if let Some((transport, api_key, base_url)) = Self::try_openrouter() {
            providers.push(ProviderSlot {
                label: "openrouter",
                transport,
                api_key,
                base_url,
            });
        }
        if let Some((transport, api_key, base_url)) = Self::try_sglang() {
            providers.push(ProviderSlot {
                label: "sglang",
                transport,
                api_key,
                base_url,
            });
        }
        if let Some((transport, api_key, base_url)) = Self::try_vllm() {
            providers.push(ProviderSlot {
                label: "vllm",
                transport,
                api_key,
                base_url,
            });
        }
        if let Some((transport, api_key, base_url)) = Self::try_xai() {
            providers.push(ProviderSlot {
                label: "xai",
                transport,
                api_key,
                base_url,
            });
        }
        if let Some((transport, api_key, base_url)) = Self::try_gemini() {
            providers.push(ProviderSlot {
                label: "gemini",
                transport,
                api_key,
                base_url,
            });
        }
        if let Some((transport, api_key, base_url)) = Self::try_anthropic() {
            providers.push(ProviderSlot {
                label: "anthropic",
                transport,
                api_key,
                base_url,
            });
        }
        let (transport, api_key, base_url) = Self::ollama_endpoint();
        providers.push(ProviderSlot {
            label: "ollama",
            transport,
            api_key,
            base_url,
        });
        providers
    }
}

/// LLM request configuration
#[derive(Clone, Debug)]
pub struct LlmRequest {
    pub model: String,
    pub messages: Vec<Message>,
    pub temperature: f64,
    pub max_tokens: Option<usize>,
    pub top_p: Option<f64>,
    pub stream: bool,
}

impl Default for LlmRequest {
    fn default() -> Self {
        Self {
            model: crate::model_config::resolve_model_from_env(
                crate::model_config::defaults::REMOTE_CHAT,
            ),
            messages: Vec::new(),
            temperature: 0.7,
            max_tokens: Some(2000),
            top_p: Some(0.9),
            stream: false,
        }
    }
}

/// Resolve runtime model by workflow + risk band.
///
/// Policy source order:
/// 1) `HSM_MODEL_ROUTING_JSON` (JSON object with `low|medium|high` model ids)
/// 2) built-in defaults
pub fn resolve_risk_based_model(
    current_model: &str,
    _workflow_pack: &str,
    risk_band: &str,
) -> (String, &'static str) {
    // Never downgrade a cloud model (openrouter/, openai/, anthropic/, etc.) to a local one.
    // Cloud models are explicitly configured; auto-routing should not override them.
    if crate::ollama_client::is_cloud_model_pub(current_model) {
        return (current_model.to_string(), "cloud_passthrough");
    }
    if let Ok(raw) = std::env::var("HSM_MODEL_ROUTING_JSON") {
        if let Ok(v) = serde_json::from_str::<Value>(&raw) {
            let key = risk_band.trim().to_ascii_lowercase();
            if let Some(model) = v.get(&key).and_then(|x| x.as_str()).map(str::trim) {
                if !model.is_empty() {
                    return (model.to_string(), "env_policy");
                }
            }
        }
    }
    // Safe default: do not silently swap model families by risk band.
    // If callers want explicit per-band routing they must set HSM_MODEL_ROUTING_JSON.
    // This prevents OpenRouter/worker sessions from drifting to legacy built-ins
    // like `mimo-v2-pro` when env policy is missing or not loaded.
    let _ = risk_band; // retained for signature compatibility and future policy hooks.
    (current_model.to_string(), "builtin")
}

/// Chat message
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Message {
    pub role: String,
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external_source: Option<ExternalContentSource>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExternalContentSource {
    CustomerEmail,
    CompanyMemory,
    Connector,
    WebContent,
    UntrustedToolOutput,
}

impl Message {
    pub fn system(content: impl Into<String>) -> Self {
        Self {
            role: "system".to_string(),
            content: content.into(),
            external_source: None,
        }
    }

    pub fn user(content: impl Into<String>) -> Self {
        Self {
            role: "user".to_string(),
            content: content.into(),
            external_source: None,
        }
    }

    pub fn assistant(content: impl Into<String>) -> Self {
        Self {
            role: "assistant".to_string(),
            content: content.into(),
            external_source: None,
        }
    }

    pub fn external(source: ExternalContentSource, content: impl Into<String>) -> Self {
        Self {
            role: "user".to_string(),
            content: content.into(),
            external_source: Some(source),
        }
    }
}

/// LLM response
#[derive(Clone, Debug)]
pub struct LlmResponse {
    pub content: String,
    pub model: String,
    pub usage: Usage,
    pub provider: LlmProvider,
    pub latency_ms: u64,
}

/// Token usage
#[derive(Clone, Debug, Default, Serialize)]
pub struct Usage {
    /// Full prompt size, including input served from or written to the
    /// provider's prompt cache.
    pub prompt_tokens: usize,
    pub completion_tokens: usize,
    pub total_tokens: usize,
    /// Cached shares of `prompt_tokens`, in the OpenAI wire shape so the
    /// serialized usage normalizes like a provider `usage` object.
    #[serde(skip_serializing_if = "PromptTokensDetails::is_empty")]
    pub prompt_tokens_details: PromptTokensDetails,
}

/// Portion of a prompt billed at cache rates rather than the full input rate.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct PromptTokensDetails {
    pub cached_tokens: usize,
    pub cache_write_tokens: usize,
}

impl PromptTokensDetails {
    fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// Reads `prompt_tokens_details` from an OpenAI-compatible `usage` object;
    /// OpenRouter adds `cache_write_tokens` beside `cached_tokens`.
    pub(crate) fn from_openai_usage(usage: &Value) -> Self {
        let details = &usage["prompt_tokens_details"];
        Self {
            cached_tokens: details["cached_tokens"].as_u64().unwrap_or(0) as usize,
            cache_write_tokens: details["cache_write_tokens"]
                .as_u64()
                .or_else(|| usage["cache_write_tokens"].as_u64())
                .unwrap_or(0) as usize,
        }
    }
}

/// `HSM_ANTHROPIC_PROMPT_CACHE=1` turns on [`apply_anthropic_cache_breakpoints`].
/// Off by default: while a caller still puts per-turn material in its system
/// prompt, a breakpoint there pays the cache-write premium on every call and
/// is never read back.
fn anthropic_prompt_cache_enabled() -> bool {
    std::env::var("HSM_ANTHROPIC_PROMPT_CACHE").is_ok_and(|value| value.trim() == "1")
}

/// Explicit prompt-cache breakpoints on the system prompt and on the message
/// before the latest one. With per-turn context carried by the latest message
/// (the Console's `HSM_AGENT_CHAT_CACHE_LAYOUT`), that message is where the
/// previous turn's request ends, so the next request reads everything up to
/// it. Empty text cannot carry a breakpoint and is left as is.
pub(crate) fn apply_anthropic_cache_breakpoints(body: &mut Value) {
    let marked = |text: &str| json!([{"type": "text", "text": text, "cache_control": {"type": "ephemeral"}}]);
    if let Some(system) = body["system"]
        .as_str()
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
    {
        body["system"] = marked(&system);
    }
    if let Some(messages) = body["messages"].as_array_mut() {
        if let Some(stable_end) = messages
            .len()
            .checked_sub(2)
            .map(|index| &mut messages[index])
        {
            if let Some(text) = stable_end["content"]
                .as_str()
                .filter(|text| !text.is_empty())
                .map(str::to_owned)
            {
                stable_end["content"] = marked(&text);
            }
        }
    }
}

/// Anthropic reports `input_tokens` as the uncached remainder; the full
/// prompt adds cache reads and writes.
pub(crate) fn anthropic_usage(usage: &Value, completion_tokens: usize) -> Usage {
    let uncached = usage["input_tokens"].as_u64().unwrap_or(0) as usize;
    let prompt_tokens_details = PromptTokensDetails {
        cached_tokens: usage["cache_read_input_tokens"].as_u64().unwrap_or(0) as usize,
        cache_write_tokens: usage["cache_creation_input_tokens"].as_u64().unwrap_or(0) as usize,
    };
    let prompt_tokens =
        uncached + prompt_tokens_details.cached_tokens + prompt_tokens_details.cache_write_tokens;
    Usage {
        prompt_tokens,
        completion_tokens,
        total_tokens: prompt_tokens + completion_tokens,
        prompt_tokens_details,
    }
}

/// Retry configuration
#[derive(Clone, Debug)]
pub struct RetryConfig {
    pub max_retries: usize,
    pub base_delay_ms: u64,
    pub max_delay_ms: u64,
    pub exponential_base: f64,
}

impl Default for RetryConfig {
    fn default() -> Self {
        Self {
            max_retries: 3,
            base_delay_ms: 1000,
            max_delay_ms: 30000,
            exponential_base: 2.0,
        }
    }
}

#[path = "parity_completion.rs"]
mod parity_completion;

/// Verified terminal response from one uncached, single-attempt evaluation.
#[derive(Clone, Debug)]
pub struct ParityCompletion {
    pub requested_model: String,
    pub response: LlmResponse,
    pub provider_label: String,
}

/// Production LLM client with failover and retry
#[derive(Clone)]
pub struct LlmClient {
    http: Client,
    /// Long-timeout client for streaming bodies (whole response can exceed default `http` timeout).
    http_stream: Client,
    providers: Vec<ProviderSlot>,
    /// Optional host-only OpenCode login store. Never share its config or HOME.
    opencode_data_home: Option<std::path::PathBuf>,
    provider_router: ProviderRouter,
    stream_watchdogs: StreamWatchdogPolicy,
    retry_config: RetryConfig,
    default_model: String,
    /// Immutable exact-model policy captured only for the Governed Analytics profile.
    /// Operational clients retain their existing provider chain and substitutions.
    governed_model_policy: Option<GovernedModelPolicy>,
    metrics: Arc<LlmMetrics>,
    /// Consecutive full-chain failures; opens breaker when ≥ threshold.
    breaker_failures: Arc<AtomicU32>,
    /// Unix millis until which `chat` returns early (bounded degradation).
    breaker_open_until_ms: Arc<AtomicU64>,
}

/// Metrics for observability
#[derive(Default)]
struct LlmMetrics {
    requests_total: std::sync::atomic::AtomicU64,
    requests_failed: std::sync::atomic::AtomicU64,
    tokens_total: std::sync::atomic::AtomicU64,
    latency_ms_sum: std::sync::atomic::AtomicU64,
}

impl LlmMetrics {
    fn record_request(&self, success: bool, tokens: usize, latency_ms: u64) {
        self.requests_total
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if !success {
            self.requests_failed
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        self.tokens_total
            .fetch_add(tokens as u64, std::sync::atomic::Ordering::Relaxed);
        self.latency_ms_sum
            .fetch_add(latency_ms, std::sync::atomic::Ordering::Relaxed);
    }

    fn get_stats(&self) -> MetricsSnapshot {
        MetricsSnapshot {
            requests_total: self
                .requests_total
                .load(std::sync::atomic::Ordering::Relaxed),
            requests_failed: self
                .requests_failed
                .load(std::sync::atomic::Ordering::Relaxed),
            tokens_total: self.tokens_total.load(std::sync::atomic::Ordering::Relaxed),
            avg_latency_ms: {
                let total = self
                    .requests_total
                    .load(std::sync::atomic::Ordering::Relaxed);
                let sum = self
                    .latency_ms_sum
                    .load(std::sync::atomic::Ordering::Relaxed);
                sum.checked_div(total).unwrap_or(0)
            },
        }
    }
}

#[derive(Clone, Debug)]
pub struct MetricsSnapshot {
    pub requests_total: u64,
    pub requests_failed: u64,
    pub tokens_total: u64,
    pub avg_latency_ms: u64,
}

/// Projected token volume of `request` for gateway spend admission: prompt
/// text counted with the model's own counter, and its output bound.
fn projected_usage(request: &LlmRequest) -> crate::company_os::model_gateway::ProjectedUsage {
    let prompt_bytes: usize = request.messages.iter().map(|m| m.content.len()).sum();
    let counter = crate::llm::token_counting::counter_for_model(&request.model);
    let prompt_tokens = hsm_agent_context::TokenCounter::count_bytes(&*counter, prompt_bytes);
    crate::company_os::model_gateway::ProjectedUsage::new(
        prompt_tokens as u64,
        request.max_tokens.map(|tokens| tokens as u64),
    )
}

fn provider_slot_matches_binding(
    slot_label: &str,
    binding: &crate::company_os::host_model_binding::HostModelBinding,
) -> bool {
    let provider = binding.provider.trim().to_ascii_lowercase();
    let slot = slot_label.trim().to_ascii_lowercase();
    // Host bindings use the transport/provider identity, not a vendor
    // executable label. Vendor-host bindings are consumed by the vendor shim
    // and therefore deliberately do not guess an inference transport here.
    matches!(
        provider.as_str(),
        "openai"
            | "openrouter"
            | "opencode"
            | "anthropic"
            | "gemini"
            | "ollama"
            | "sglang"
            | "vllm"
            | "xai"
    ) && provider == slot
}

fn validate_host_model_request(
    request_model: &str,
) -> Result<Option<crate::company_os::host_model_binding::HostModelBinding>> {
    let Some(binding) = crate::company_os::model_gateway::active_host_model_binding() else {
        return Ok(None);
    };
    binding
        .validate_for_event()
        .map_err(|error| anyhow!("host model binding refused before provider dispatch: {error}"))?;
    if request_model.trim() != binding.effective_model {
        return Err(anyhow!(
            "host-bound LLM request model contradicts its immutable effective model (requested={:?}, effective={:?})",
            request_model,
            binding.effective_model
        ));
    }
    Ok(Some(binding))
}

fn validate_host_model_response(
    provider_label: &str,
    binding: &crate::company_os::host_model_binding::HostModelBinding,
    response: &LlmResponse,
) -> Result<()> {
    if !provider_slot_matches_binding(provider_label, binding) {
        return Err(anyhow!(
            "host-bound provider response contradicts its immutable provider (slot={provider_label:?}, binding={:?})",
            binding.provider
        ));
    }
    let reported = response.model.trim();
    if reported.is_empty() || reported.eq_ignore_ascii_case("unknown") {
        return Err(anyhow!(
            "host-bound provider did not report a usable model identity"
        ));
    }
    let exact = reported == binding.effective_model;
    let openrouter_wrapper_equivalent = provider_label.eq_ignore_ascii_case("openrouter")
        && binding
            .effective_model
            .strip_prefix("openrouter/")
            .is_some_and(|model| model == reported);
    if !exact && !openrouter_wrapper_equivalent {
        return Err(anyhow!(
            "host-bound provider reported a contradictory model (reported={reported:?}, effective={:?})",
            binding.effective_model
        ));
    }
    Ok(())
}

impl LlmClient {
    /// Strict non-run parity completion. Ambiguous provider configuration is
    /// refused; operational cache/fallback/model-recovery behavior is untouched.
    pub async fn complete_parity(&self, model: &str, prompt: &str) -> Result<ParityCompletion> {
        if crate::company_os::model_gateway::active_host_model_binding().is_some() {
            return Err(anyhow!("parity_run_context_unsupported"));
        }
        if let Some(policy) = self.governed_model_policy.as_ref() {
            policy
                .selection()
                .validate_request_model(model)
                .map_err(|_| anyhow!("parity_governed_model_refused"))?;
        }
        let mut eligible = self
            .providers
            .iter()
            .filter(|slot| slot.serves_model(model));
        let slot = eligible
            .next()
            .ok_or_else(|| anyhow!("parity_provider_unavailable"))?;
        if eligible.next().is_some() {
            return Err(anyhow!("parity_provider_ambiguous"));
        }
        if self
            .governed_model_policy
            .as_ref()
            .is_some_and(|policy| slot.label != policy.provider)
        {
            return Err(anyhow!("parity_governed_provider_refused"));
        }
        let started = Instant::now();
        let mut response = if slot.transport == LlmProvider::OpenCode {
            anyhow::ensure!(
                !prompt.trim().is_empty() && prompt.len() <= 64 * 1024,
                "parity_prompt_invalid"
            );
            let request = LlmRequest {
                model: model.to_owned(),
                messages: vec![Message::user(prompt)],
                temperature: 0.0,
                max_tokens: Some(400),
                top_p: None,
                stream: false,
            };
            super::opencode::complete(
                &slot.base_url,
                self.opencode_data_home.as_deref(),
                &request,
                Duration::from_secs(30),
            )
            .await?
        } else {
            let wire = match slot.transport {
                LlmProvider::OpenCode => unreachable!("handled by the CLI"),
                LlmProvider::OpenAi | LlmProvider::Gemini => parity_completion::Wire::OpenAi,
                LlmProvider::Anthropic => parity_completion::Wire::Anthropic,
                LlmProvider::Ollama => parity_completion::Wire::Ollama,
            };
            let value =
                parity_completion::complete(wire, &slot.base_url, &slot.api_key, model, prompt)
                    .await?;
            match wire {
                parity_completion::Wire::OpenAi => {
                    self.parse_openai_response(value, slot.transport.clone())?
                }
                parity_completion::Wire::Anthropic => self.parse_anthropic_response(value)?,
                parity_completion::Wire::Ollama => self.parse_ollama_response(value)?,
            }
        };
        if let Some(policy) = self.governed_model_policy.as_ref() {
            policy
                .selection()
                .validate_reported_model(&response.model)
                .map_err(|_| anyhow!("parity_governed_reported_model_refused"))?;
        }
        response.latency_ms = started.elapsed().as_millis() as u64;
        Ok(ParityCompletion {
            requested_model: model.to_owned(),
            response,
            provider_label: slot.label.to_owned(),
        })
    }

    #[cfg(test)]
    pub(crate) fn openai_compatible_for_test(base_url: String) -> Self {
        let provider_router = ProviderGuardrailConfig::default()
            .build_router(["test"])
            .expect("test provider route");
        Self {
            http: Client::new(),
            http_stream: Client::new(),
            providers: vec![ProviderSlot {
                label: "test",
                transport: LlmProvider::OpenAi,
                api_key: "test-key".to_string(),
                base_url,
            }],
            provider_router,
            stream_watchdogs: StreamWatchdogPolicy::default(),
            retry_config: RetryConfig {
                max_retries: 0,
                ..RetryConfig::default()
            },
            default_model: "test-model".to_string(),
            opencode_data_home: None,
            governed_model_policy: None,
            metrics: Arc::new(LlmMetrics::default()),
            breaker_failures: Arc::new(AtomicU32::new(0)),
            breaker_open_until_ms: Arc::new(AtomicU64::new(0)),
        }
    }

    fn infer_context_window(model: &str) -> &'static str {
        let m = model.to_ascii_lowercase();
        if m.contains("gemini-2.5") || m.contains("gemini-1.5") {
            "1M"
        } else if m.contains("gpt-4o") || m.contains("gpt-4") {
            "128k"
        } else if m.contains("claude") {
            "200k"
        } else if m.contains("mimo") {
            "256k"
        } else {
            "auto"
        }
    }

    fn selected_provider_indices(&self) -> Vec<usize> {
        let host_binding = crate::company_os::model_gateway::active_host_model_binding();
        self.providers
            .iter()
            .enumerate()
            .filter_map(|(index, slot)| {
                (self
                    .governed_model_policy
                    .as_ref()
                    .is_none_or(|policy| slot.label == policy.provider)
                    && host_binding
                        .as_ref()
                        .is_none_or(|binding| provider_slot_matches_binding(slot.label, binding)))
                .then_some(index)
            })
            .collect()
    }

    // OpenCode is an explicitly selected, single-model route. Neither a
    // quota refusal nor missing configuration can enter the HTTP chain.
    fn providers_for_model(&self, model: &str) -> Result<Vec<usize>> {
        let free = model.trim() == crate::model_config::OPENCODE_FREE_MODEL;
        let mut eligible = self.selected_provider_indices();
        eligible.retain(|&i| self.providers[i].serves_model(model));
        if free {
            anyhow::ensure!(
                !eligible.is_empty(),
                "OpenCode free model requires an admitted opencode provider"
            );
            eligible.truncate(1);
        }
        Ok(eligible)
    }

    #[cfg(test)]
    fn selected_provider_labels(&self) -> Vec<&'static str> {
        self.selected_provider_indices()
            .into_iter()
            .map(|index| self.providers[index].label)
            .collect()
    }

    /// Create new LLM client from environment variables
    pub fn new() -> Result<Self> {
        openrouter_endpoint().map_err(anyhow::Error::msg)?;
        let providers = LlmProvider::slots_from_env();
        if providers
            .iter()
            .any(|slot| slot.transport == LlmProvider::OpenCode)
        {
            company_os_core::credential_boundary::CredentialBoundaryConfig::from_env()?
                .validate_provider("opencode", "", None)?;
        }
        let governed_model_policy = GovernedModelPolicy::from_environment()?;

        if providers.is_empty() {
            return Err(anyhow!(
                "No LLM providers configured. Set one of: OPENAI_API_KEY, OPENROUTER_API_KEY, ANTHROPIC_API_KEY, or OLLAMA_URL"
            ));
        }
        if let Some(policy) = governed_model_policy.as_ref() {
            if !providers.iter().any(|slot| slot.label == policy.provider) {
                return Err(anyhow!(
                    "Governed Analytics selected provider {:?} is not configured",
                    policy.provider
                ));
            }
        }

        info!(
            "Initialized LLM client with {} provider(s)",
            providers.len()
        );

        let http = Client::builder()
            .timeout(crate::llm::policy::http_timeout())
            .redirect(RedirectPolicy::none())
            .pool_max_idle_per_host(10)
            .build()?;

        let stream_secs: u64 = std::env::var("HSM_LLM_STREAM_TIMEOUT_SECS")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(600);
        let http_stream = Client::builder()
            .timeout(Duration::from_secs(stream_secs.max(30)))
            .redirect(RedirectPolicy::none())
            .pool_max_idle_per_host(10)
            .build()?;

        let provider_guardrails = ProviderGuardrailConfig::from_env()?;
        let provider_router =
            provider_guardrails.build_router(providers.iter().map(|slot| slot.label))?;

        Ok(Self {
            http,
            http_stream,
            providers,
            provider_router,
            stream_watchdogs: provider_guardrails.stream,
            opencode_data_home: std::env::var_os("HSM_OPENCODE_DATA_HOME").map(Into::into),
            retry_config: crate::llm::policy::retry_config_from_env(),
            default_model: std::env::var("DEFAULT_LLM_MODEL").unwrap_or_else(|_| {
                crate::model_config::resolve_model_from_env(
                    crate::model_config::defaults::REMOTE_CHAT,
                )
            }),
            governed_model_policy,
            metrics: Arc::new(LlmMetrics::default()),
            breaker_failures: Arc::new(AtomicU32::new(0)),
            breaker_open_until_ms: Arc::new(AtomicU64::new(0)),
        })
    }

    /// Create with custom retry config
    pub fn with_retry_config(mut self, config: RetryConfig) -> Self {
        self.retry_config = config;
        self
    }

    /// Send chat completion request with automatic failover
    #[instrument(skip(self, request))]
    pub async fn chat(&self, mut request: LlmRequest) -> Result<LlmResponse> {
        let host_binding = validate_host_model_request(&request.model)?;
        // An adopted model may only use the gateway snapshot for this run.
        // Resolve it before any provider observation, cache, or dispatch.
        let admitted = match &host_binding {
            Some(binding) if binding.source == crate::company_os::host_model_binding::SOURCE_COMPANY_ADOPTED_FALLBACK => {
                Some(crate::company_os::agent_transport_adapter::ChatTransportConfig::from_active_company(&request.model)?)
            }
            _ => None,
        };
        if let Some(policy) = self.governed_model_policy.as_ref() {
            policy
                .selection()
                .validate_request_model(&request.model)
                .map_err(|error| {
                    anyhow!("Governed Analytics model selection refused: {error:?}")
                })?;
        }
        let _llm_span = crate::harness::llm_chat_span(&request.model, None, None);
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        if now_ms < self.breaker_open_until_ms.load(Ordering::SeqCst) {
            return Err(anyhow!(
                "LLM circuit breaker cooling down (set HSM_LLM_BREAKER_* or wait)"
            ));
        }

        if request.stream {
            return Err(anyhow!(
                "LlmClient::chat is non-streaming; use LlmClient::chat_stream() for stream: true semantics"
            ));
        }

        // Eval-cache check (opt-in via HSM_EVAL_CACHE_DIR). Runs *before* the
        // output-token cap so the cache key reflects the caller's request as
        // submitted, not the post-cap variant. A hit short-circuits the entire
        // provider chain — no network call, no token spend, no metrics drift
        // (cached entries report latency_ms=0).
        //
        // The pre-cap request is also retained as `eval_cache_req_key` and used
        // to *store* the response on success, so the next identical call hits
        // the cache regardless of whether HSM_LLM_MAX_OUTPUT_TOKENS changes.
        let eligible = self.providers_for_model(&request.model)?;
        let eval_cache = if host_binding.is_some()
            || self.governed_model_policy.is_some()
            || request.model.trim() == crate::model_config::OPENCODE_FREE_MODEL
        {
            None
        } else {
            crate::llm::eval_cache::EvalCache::from_env()
        };
        let eval_cache_req_key = eval_cache.as_ref().map(|_| request.clone());
        if let Some(ref c) = eval_cache {
            if let Some(hit) = c.lookup_any(&request.model, &request).await {
                debug!(model = %request.model, "eval-cache hit — skipping provider chain");
                return Ok(hit);
            }
        }

        if let Ok(cap) = std::env::var("HSM_LLM_MAX_OUTPUT_TOKENS") {
            if let Ok(cap_n) = cap.parse::<usize>() {
                if let Some(ref mut mt) = request.max_tokens {
                    *mt = (*mt).min(cap_n);
                }
            }
        }

        if eligible
            .iter()
            .any(|index| self.providers[*index].label != "ollama")
        {
            observe_sensitive_external_model_request(&self.http, &request).await;
        }

        let start = std::time::Instant::now();
        let mut last_error = None;

        // Resolve one route plan per logical request. `NextRequest` starts at
        // the configured primary; `Sticky` starts at the last successful
        // fallback. Governed selection can narrow the candidates but cannot
        // introduce or reorder providers on its own.
        let route = self.provider_router.plan(&eligible).await?;
        for index in route {
            let slot = &self.providers[index];
            let (api_key, base_url) = match &admitted {
                Some(target) if slot.label == "ollama" => (
                    "",
                    target
                        .base_url
                        .strip_suffix("/v1")
                        .unwrap_or(&target.base_url),
                ),
                Some(target) => (
                    target.api_key.as_deref().unwrap_or_default(),
                    target.base_url.as_str(),
                ),
                None => (slot.api_key.as_str(), slot.base_url.as_str()),
            };
            match self
                .try_provider(
                    request.clone(),
                    index,
                    &slot.transport,
                    slot.label,
                    api_key,
                    base_url,
                )
                .await
            {
                Ok((response, distributed_lease)) => {
                    let response = if let Some(binding) = host_binding.as_ref() {
                        validate_host_model_response(slot.label, binding, &response)?;
                        LlmResponse {
                            // Provider APIs may report an OpenRouter wrapper
                            // without its `openrouter/` prefix. Receipts use
                            // the immutable admitted effective model after
                            // that bounded equivalence check.
                            model: binding.effective_model.clone(),
                            ..response
                        }
                    } else {
                        response
                    };
                    if let Some(policy) = self.governed_model_policy.as_ref() {
                        policy
                            .selection()
                            .validate_reported_model(&response.model)
                            .map_err(|error| {
                                anyhow!(
                                    "Governed Analytics provider model mismatch; response refused: {error:?}"
                                )
                            })?;
                    }
                    // A contradictory or unverified response never becomes
                    // the sticky route merely because its HTTP request
                    // completed.
                    self.provider_router.record_success(index).await?;
                    self.breaker_failures.store(0, Ordering::SeqCst);
                    let latency_ms = start.elapsed().as_millis() as u64;
                    let tokens = response.usage.total_tokens;
                    if let Some(lease) = distributed_lease.as_ref() {
                        let budget_result =
                            crate::company_os::model_gateway::charge_active_provider_response_budget(
                                &lease.response_budget_key(),
                                tokens,
                                latency_ms,
                                None,
                            )
                            .await;
                        let release_result = lease.release().await;
                        budget_result.map_err(anyhow::Error::msg)?;
                        release_result.map_err(anyhow::Error::msg)?;
                    }
                    self.metrics.record_request(true, tokens, latency_ms);
                    // Ollama excludes KV hits and OpenCode adds its own
                    // system context. Both would skew the learned ratio.
                    if !matches!(slot.label, "ollama" | "opencode") {
                        crate::llm::token_counting::observe_prompt_usage(
                            &request.model,
                            request.messages.iter().map(|m| m.content.len()).sum(),
                            response.usage.prompt_tokens as u64,
                        );
                    }
                    if let Some(metrics) = crate::control_loop_metrics::global() {
                        metrics.observe_llm_request(
                            true,
                            response.usage.prompt_tokens as u64,
                            response.usage.completion_tokens as u64,
                            latency_ms as f64 / 1000.0,
                        );
                    }

                    info!(
                        provider = %slot.label,
                        model = %response.model,
                        context_window = %Self::infer_context_window(&response.model),
                        latency_ms = latency_ms,
                        tokens = tokens,
                        "LLM request succeeded"
                    );

                    crate::telemetry::client().record_technical(
                        "llm.chat.success",
                        json!({
                            "provider": slot.label,
                            "model": response.model,
                            "context_window": Self::infer_context_window(&response.model),
                            "latency_ms": latency_ms,
                            "total_tokens": tokens,
                        }),
                    );

                    let final_response = LlmResponse {
                        latency_ms,
                        ..response
                    };

                    // Eval-cache store (opt-in). Keyed by the *pre-cap* request
                    // captured above so a future identical caller hits the cache
                    // regardless of HSM_LLM_MAX_OUTPUT_TOKENS drift. Provider
                    // label is taken from the slot that actually served the
                    // request — different providers serving the same prompt are
                    // separate cache entries on purpose.
                    if let (Some(ref c), Some(ref pre)) = (&eval_cache, &eval_cache_req_key) {
                        c.record(slot.label, &pre.model, pre, &final_response).await;
                    }

                    return Ok(final_response);
                }
                Err(e) => {
                    warn!(provider = %slot.label, error = %e, "Provider failed, trying next");
                    last_error = Some(e);
                }
            }
        }

        // All providers failed
        let latency_ms = start.elapsed().as_millis() as u64;
        self.metrics.record_request(false, 0, latency_ms);
        if let Some(metrics) = crate::control_loop_metrics::global() {
            metrics.observe_llm_request(false, 0, 0, latency_ms as f64 / 1000.0);
        }

        let fails = self.breaker_failures.fetch_add(1, Ordering::SeqCst) + 1;
        let thresh: u32 = std::env::var("HSM_LLM_BREAKER_FAILURES")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(5);
        if fails >= thresh {
            let cool_ms: u64 = std::env::var("HSM_LLM_BREAKER_COOL_MS")
                .ok()
                .and_then(|s| s.parse().ok())
                .unwrap_or(30_000);
            let now2 = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64;
            self.breaker_open_until_ms
                .store(now2.saturating_add(cool_ms), Ordering::SeqCst);
            warn!(
                cool_ms,
                "LLM circuit breaker opened after repeated failures"
            );
        }

        error!("All LLM providers failed");

        let breaker_opened = fails >= thresh;
        crate::telemetry::client().record_technical(
            "llm.chat.failure",
            json!({
                "latency_ms": latency_ms,
                "breaker_opened": breaker_opened,
            }),
        );

        // Preserve the typed retry interval on the single, free-only CLI route.
        if request.model == crate::model_config::OPENCODE_FREE_MODEL {
            if let Some(error) = last_error {
                return Err(error);
            }
        }
        Err(anyhow!(
            "All providers failed. Last error: {}",
            last_error.unwrap_or_else(|| anyhow!("Unknown error"))
        ))
    }

    /// Default chat model from env (`DEFAULT_LLM_MODEL` / Ollama resolution).
    pub fn default_model(&self) -> &str {
        self.default_model.as_str()
    }

    /// Streaming chat with provider failover (no per-chunk retries; tries next slot on HTTP/open errors).
    #[instrument(skip(self, request))]
    pub async fn chat_stream(
        &self,
        mut request: LlmRequest,
    ) -> Result<
        Pin<Box<dyn Stream<Item = anyhow::Result<crate::llm::streaming::LlmStreamEvent>> + Send>>,
    > {
        let host_binding = validate_host_model_request(&request.model)?;
        // The normalized streaming event does not expose the provider's
        // selected model until its terminal `Done` frame.  Returning deltas
        // before that observation would let a contradictory provider stream
        // leak output under the admitted model's receipt.  Refuse the
        // unverifiable path rather than silently weakening host authority;
        // attended vendor hosts stream through their own harness, while
        // Company fallback runs use the receipt-bound non-streaming path.
        if host_binding.is_some() {
            return Err(anyhow!(
                "host-bound streaming is unavailable until provider model identity can be verified before the first delta"
            ));
        }
        if self.governed_model_policy.is_some() {
            return Err(anyhow!(
                "streaming is disabled in Governed Analytics until exact provider-reported model identity can be receipt-bound"
            ));
        }
        let _llm_span = crate::harness::llm_chat_span(&request.model, None, None);
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        if now_ms < self.breaker_open_until_ms.load(Ordering::SeqCst) {
            return Err(anyhow!(
                "LLM circuit breaker cooling down (set HSM_LLM_BREAKER_* or wait)"
            ));
        }

        if request.model.trim() == crate::model_config::OPENCODE_FREE_MODEL {
            // Only expose text once the exported session confirms the model.
            request.stream = false;
            let response = self.chat(request).await?;
            use super::streaming::LlmStreamEvent::{Delta, Done};
            return Ok(Box::pin(futures_util::stream::iter([
                Ok(Delta {
                    text: response.content,
                }),
                Ok(Done {
                    model: response.model,
                    usage: Some(response.usage),
                    provider: response.provider,
                }),
            ])));
        }
        request.stream = true;

        if let Ok(cap) = std::env::var("HSM_LLM_MAX_OUTPUT_TOKENS") {
            if let Ok(cap_n) = cap.parse::<usize>() {
                if let Some(ref mut mt) = request.max_tokens {
                    *mt = (*mt).min(cap_n);
                }
            }
        }

        let eligible = self.providers_for_model(&request.model)?;
        if eligible
            .iter()
            .any(|index| self.providers[*index].label != "ollama")
        {
            observe_sensitive_external_model_request(&self.http, &request).await;
        }

        let mut last_error = None;
        let route = self.provider_router.plan(&eligible).await?;
        for index in route {
            let permit = self.provider_router.acquire(index).await?;
            let slot = &self.providers[index];
            let stream_started_at = Instant::now();
            let distributed_lease =
                crate::company_os::model_gateway::acquire_active_provider_capacity(
                    slot.label,
                    &request.model,
                    projected_usage(&request),
                )
                .await
                .map_err(anyhow::Error::msg)?;
            match self
                .post_stream_request(
                    &request,
                    &slot.transport,
                    slot.label,
                    &slot.api_key,
                    &slot.base_url,
                )
                .await
            {
                Ok(response) => {
                    let status = response.status();
                    if !status.is_success() {
                        let body = read_response_text_limited(response)
                            .await
                            .unwrap_or_default();
                        warn!(
                            provider = %slot.label,
                            status = %status,
                            "streaming request rejected"
                        );
                        last_error = Some(anyhow!("HTTP {}: {}", status, body));
                        continue;
                    }
                    let mut stream: Pin<
                        Box<
                            dyn Stream<Item = anyhow::Result<crate::llm::streaming::LlmStreamEvent>>
                                + Send,
                        >,
                    > = match slot.transport {
                        LlmProvider::OpenCode => unreachable!("CLI responses are buffered"),
                        LlmProvider::OpenAi | LlmProvider::Gemini => {
                            crate::llm::streaming::openai_sse_stream(
                                response,
                                slot.transport.clone(),
                            )
                        }
                        LlmProvider::Anthropic => {
                            crate::llm::streaming::anthropic_sse_stream(response)
                        }
                        LlmProvider::Ollama => {
                            crate::llm::streaming::ollama_ndjson_stream(response)
                        }
                    };
                    let first = match wait_for_first_event(
                        &mut stream,
                        self.stream_watchdogs,
                        slot.label,
                    )
                    .await
                    {
                        Ok(first) => first,
                        Err(error) => {
                            warn!(
                                provider = %slot.label,
                                error = %error,
                                "stream failed before first semantic event; trying next provider"
                            );
                            last_error = Some(error);
                            continue;
                        }
                    };
                    self.provider_router.record_success(index).await?;
                    self.breaker_failures.store(0, Ordering::SeqCst);
                    let guarded = prepend_and_watch_idle(
                        first,
                        stream,
                        self.stream_watchdogs,
                        slot.label.to_owned(),
                        permit,
                        None,
                    );
                    return Ok(meter_company_stream(
                        guarded,
                        distributed_lease,
                        stream_started_at,
                    ));
                }
                Err(e) => {
                    if let Some(lease) = distributed_lease.as_ref() {
                        if let Err(error) = lease.release().await {
                            warn!(provider = %slot.label, %error, "distributed provider lease release failed after streaming-open error");
                        }
                    }
                    warn!(provider = %slot.label, error = %e, "streaming open failed, trying next");
                    last_error = Some(e);
                }
            }
        }

        let fails = self.breaker_failures.fetch_add(1, Ordering::SeqCst) + 1;
        let thresh: u32 = std::env::var("HSM_LLM_BREAKER_FAILURES")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(5);
        if fails >= thresh {
            let cool_ms: u64 = std::env::var("HSM_LLM_BREAKER_COOL_MS")
                .ok()
                .and_then(|s| s.parse().ok())
                .unwrap_or(30_000);
            let now2 = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64;
            self.breaker_open_until_ms
                .store(now2.saturating_add(cool_ms), Ordering::SeqCst);
        }

        Err(anyhow!(
            "All streaming providers failed. Last error: {}",
            last_error.unwrap_or_else(|| anyhow!("Unknown error"))
        ))
    }

    async fn post_stream_request(
        &self,
        request: &LlmRequest,
        provider: &LlmProvider,
        provider_label: &str,
        api_key: &str,
        base_url: &str,
    ) -> Result<Response> {
        let _ = provider_label;
        match provider {
            LlmProvider::OpenCode => unreachable!("CLI responses are buffered"),
            LlmProvider::OpenAi | LlmProvider::Gemini => {
                let url = format!("{}/chat/completions", base_url);
                let model = Self::openai_compatible_model_id(request.model.as_str(), base_url);
                let mut messages = request
                    .messages
                    .iter()
                    .map(|m| {
                        json!({
                            "role": m.role,
                            "content": m.content
                        })
                    })
                    .collect::<Vec<_>>();
                if provider_label.eq_ignore_ascii_case("xai") {
                    if let Ok(prefill) = std::env::var("HSM_XAI_THINKING_PREFILL") {
                        let trimmed = prefill.trim();
                        if !trimmed.is_empty() {
                            messages.push(json!({
                                "role": "assistant",
                                "content": trimmed,
                            }));
                        }
                    }
                }
                let body = json!({
                    "model": model,
                    "messages": messages,
                    "temperature": request.temperature,
                    "max_tokens": request.max_tokens,
                    "top_p": request.top_p,
                    "stream": true,
                });
                let req = self
                    .http_stream
                    .post(&url)
                    .header("Authorization", format!("Bearer {}", api_key))
                    .header("Content-Type", "application/json");
                req.json(&body).send().await.map_err(anyhow::Error::from)
            }
            LlmProvider::Anthropic => {
                let url = format!("{}/messages", base_url);
                let system_msg = request
                    .messages
                    .iter()
                    .find(|m| m.role == "system")
                    .map(|m| m.content.clone());
                let messages: Vec<_> = request
                    .messages
                    .iter()
                    .filter(|m| m.role != "system")
                    .map(|m| {
                        json!({
                            "role": if m.role == "user" { "user" } else { "assistant" },
                            "content": m.content
                        })
                    })
                    .collect();
                let mut body = json!({
                    "model": request.model,
                    "messages": messages,
                    "temperature": request.temperature,
                    "max_tokens": request.max_tokens.unwrap_or(4096),
                    "stream": true,
                });
                if let Some(system) = system_msg {
                    body["system"] = json!(system);
                }
                self.http_stream
                    .post(&url)
                    .header("x-api-key", api_key)
                    .header("anthropic-version", "2023-06-01")
                    .header("Content-Type", "application/json")
                    .json(&body)
                    .send()
                    .await
                    .map_err(anyhow::Error::from)
            }
            LlmProvider::Ollama => {
                let url = format!("{}/api/chat", base_url);
                let model = self.ollama_model_id(&request.model);
                let body = json!({
                    "model": model,
                    "messages": request.messages.iter().map(|m| json!({
                        "role": m.role,
                        "content": m.content
                    })).collect::<Vec<_>>(),
                    "options": {
                        "temperature": request.temperature,
                        "top_p": request.top_p,
                    },
                    "stream": true,
                });
                self.http_stream
                    .post(&url)
                    .header("Content-Type", "application/json")
                    .json(&body)
                    .send()
                    .await
                    .map_err(anyhow::Error::from)
            }
        }
    }

    /// Try a single provider with retry logic
    async fn try_provider(
        &self,
        request: LlmRequest,
        provider_index: usize,
        provider: &LlmProvider,
        provider_label: &str,
        api_key: &str,
        base_url: &str,
    ) -> Result<(
        LlmResponse,
        Option<crate::company_os::model_gateway::ActiveProviderCapacityLease>,
    )> {
        let mut last_error = None;
        let mut retry_after_hint: Option<u64> = None;

        let retry_policy = self.declared_retry_policy();
        for attempt in 0..retry_policy.max_attempts {
            if attempt > 0 {
                let retry_after = retry_after_hint.take();
                let scheduled = effective_retry_delay(
                    retry_policy.backoff_for(attempt.saturating_add(1)),
                    retry_after,
                    retry_policy.max_backoff_ms,
                );
                // Never jitter below a server-requested Retry-After.
                let delay = jittered_retry_delay(scheduled, retry_policy.max_backoff_ms)
                    .max(retry_after.unwrap_or(0).min(RETRY_AFTER_CAP_MS))
                    .min(retry_policy.max_backoff_ms);
                warn!(
                    provider = %provider_label,
                    attempt = attempt,
                    delay_ms = delay,
                    "Retrying LLM request"
                );
                sleep(Duration::from_millis(delay)).await;
            }

            // Do not occupy provider capacity while sleeping between retry
            // attempts. The permit covers exactly one external request.
            let _permit = self.provider_router.acquire(provider_index).await?;
            let distributed_lease =
                crate::company_os::model_gateway::acquire_active_provider_capacity(
                    provider_label,
                    &request.model,
                    projected_usage(&request),
                )
                .await
                .map_err(anyhow::Error::msg)?;
            let outcome = self
                .send_request(request.clone(), provider, provider_label, api_key, base_url)
                .await;
            match outcome {
                Ok(response) => return Ok((response, distributed_lease)),
                Err(e) => {
                    if let Some(lease) = distributed_lease.as_ref() {
                        lease.release().await.map_err(anyhow::Error::msg)?;
                    }
                    if *provider == LlmProvider::OpenCode {
                        return Err(e);
                    }
                    // Don't retry on HTTP 4xx EXCEPT 429 (rate limit) — free-tier models
                    // have tight rate caps that reset within 60s.
                    if let Some(http) = root_http_err(&e) {
                        if http.is_client_error() && http.status != 429 {
                            warn!(
                                provider = %provider_label,
                                status = http.status,
                                "LLM HTTP client error; not retrying this provider"
                            );
                            return Err(e);
                        }
                        if http.status == 429 {
                            // Fail fast to the next provider in HSM_LLM_PROVIDER_ORDER (P1-07).
                            warn!(
                                provider = %provider_label,
                                "Rate limited (429); failing over to next provider"
                            );
                            return Err(e);
                        }
                        // Honor the provider's Retry-After on retryable errors.
                        retry_after_hint = http.retry_after_ms;
                    }
                    last_error = Some(e);
                }
            }
        }

        Err(anyhow!(
            "Max retries exceeded. Last error: {}",
            last_error.unwrap_or_else(|| anyhow!("Unknown error"))
        ))
    }

    /// Calculate exponential backoff delay.
    ///
    /// Delegates to the declarative [`RetryPolicy`] rather than hand-rolling
    /// the schedule (bead `hsm-airflow-primitives-nwy.5`: retry is data on a
    /// step, not behaviour repeated per call site). `attempt` here is 0-based
    /// with 0 meaning the first try; the policy is 1-based, hence the `+ 1`.
    /// `retry_backoff_schedules_match` pins the two schedules as identical.
    ///
    /// One deliberate difference: the policy clamps a multiplier below 1.0 up
    /// to 1.0, so a misconfigured `exponential_base` can no longer produce a
    /// *shrinking* backoff that retries harder the worse things get.
    #[cfg(test)]
    fn calculate_backoff(&self, attempt: usize) -> u64 {
        self.declared_retry_policy()
            .backoff_for(u32::try_from(attempt).unwrap_or(u32::MAX).saturating_add(1))
    }

    /// This client's retry configuration expressed as the canonical policy.
    ///
    /// The retry loop consumes this policy's attempt ceiling and backoff
    /// schedule. HTTP status classification remains transport-owned (4xx does
    /// not retry, while 429 fails over immediately); `retryable` is therefore
    /// left unset rather than claiming a second failure-classification owner.
    fn declared_retry_policy(&self) -> RetryPolicy {
        RetryPolicy {
            max_attempts: u32::try_from(self.retry_config.max_retries)
                .unwrap_or(u32::MAX)
                .saturating_add(1),
            initial_backoff_ms: self.retry_config.base_delay_ms,
            max_backoff_ms: self.retry_config.max_delay_ms,
            backoff_multiplier: self.retry_config.exponential_base,
            retryable: None,
        }
    }

    /// Send actual HTTP request to provider
    async fn send_request(
        &self,
        request: LlmRequest,
        provider: &LlmProvider,
        provider_label: &str,
        api_key: &str,
        base_url: &str,
    ) -> Result<LlmResponse> {
        match provider {
            LlmProvider::OpenCode => {
                super::opencode::complete(
                    base_url,
                    self.opencode_data_home.as_deref(),
                    &request,
                    super::policy::http_timeout(),
                )
                .await
            }
            LlmProvider::OpenAi | LlmProvider::Gemini => {
                self.send_openai_request(request, api_key, base_url, provider_label)
                    .await
            }
            LlmProvider::Anthropic => {
                self.send_anthropic_request(request, api_key, base_url)
                    .await
            }
            LlmProvider::Ollama => self.send_ollama_request(request, base_url).await,
        }
    }

    /// OpenRouter rejects `openrouter/openai/...` (400); their IDs are `openai/...`, `anthropic/...`, etc.
    fn openai_compatible_model_id(model: &str, base_url: &str) -> String {
        let m = model.trim();
        if base_url.to_ascii_lowercase().contains("openrouter") {
            if let Some(rest) = m.strip_prefix("openrouter/").map(str::trim) {
                // Keep OpenRouter-native ids like `openrouter/elephant-alpha`.
                // Strip only wrapper ids like `openrouter/openai/gpt-4o`.
                if rest.contains('/') && !rest.is_empty() {
                    return rest.to_string();
                }
            }
            m.to_string()
        } else {
            m.to_string()
        }
    }

    /// If a cloud-only model id leaks into an Ollama call, swap to a local fallback.
    fn ollama_model_id(&self, model: &str) -> String {
        let m = model.trim();
        // A host-bound run is already admitted to one exact effective model.
        // Never recover an unavailable tag by silently selecting a different
        // installed Ollama model on this path.
        if crate::company_os::model_gateway::active_host_model_binding().is_some() {
            return m.to_string();
        }
        if self.governed_model_policy.is_some() {
            return m.to_string();
        }
        let lowered = m.to_ascii_lowercase();
        let looks_cloud = lowered.contains("claude")
            || lowered.contains("gpt-")
            || lowered.contains("gemini")
            || lowered.contains("gemma-")
            || lowered.contains("anthropic/")
            || lowered.contains("openai/")
            || lowered.contains("google/")
            || lowered.contains("xai/")
            || lowered.contains("openrouter/")
            || m.contains(":free");
        if looks_cloud {
            let local = crate::model_config::resolve_model_from_env(
                crate::model_config::defaults::LOCAL_SMALL_CHAT,
            );
            // OpenRouter-style ids in OLLAMA_MODEL are not valid Ollama tags.
            if local.contains(":free") || local.contains('/') {
                return crate::model_config::defaults::LOCAL_SMALL_CHAT.to_string();
            }
            local
        } else {
            m.to_string()
        }
    }

    /// OpenAI API request
    async fn send_openai_request(
        &self,
        request: LlmRequest,
        api_key: &str,
        base_url: &str,
        provider_label: &str,
    ) -> Result<LlmResponse> {
        let url = format!("{}/chat/completions", base_url);
        let model = Self::openai_compatible_model_id(request.model.as_str(), base_url);
        let mut messages = request
            .messages
            .iter()
            .map(|m| {
                json!({
                    "role": m.role,
                    "content": m.content
                })
            })
            .collect::<Vec<_>>();
        if provider_label.eq_ignore_ascii_case("xai") {
            if let Ok(prefill) = std::env::var("HSM_XAI_THINKING_PREFILL") {
                let trimmed = prefill.trim();
                if !trimmed.is_empty() {
                    messages.push(json!({
                        "role": "assistant",
                        "content": trimmed
                    }));
                }
            }
        }

        let body = json!({
            "model": model,
            "messages": messages,
            "temperature": request.temperature,
            "max_tokens": request.max_tokens,
            "top_p": request.top_p,
            "stream": request.stream,
        });

        let req = self
            .http
            .post(&url)
            .header("Authorization", format!("Bearer {}", api_key))
            .header("Content-Type", "application/json");
        let response = req.json(&body).send().await?;

        self.handle_response(response, LlmProvider::OpenAi).await
    }

    /// Anthropic API request
    async fn send_anthropic_request(
        &self,
        request: LlmRequest,
        api_key: &str,
        base_url: &str,
    ) -> Result<LlmResponse> {
        let url = format!("{}/messages", base_url);

        // Convert messages to Anthropic format
        let system_msg = request
            .messages
            .iter()
            .find(|m| m.role == "system")
            .map(|m| m.content.clone());

        let messages: Vec<_> = request
            .messages
            .iter()
            .filter(|m| m.role != "system")
            .map(|m| {
                json!({
                    "role": if m.role == "user" { "user" } else { "assistant" },
                    "content": m.content
                })
            })
            .collect();

        // Anthropic does not allow both temperature and top_p simultaneously.
        // Send only temperature (the more commonly used parameter).
        let mut body = json!({
            "model": request.model,
            "messages": messages,
            "temperature": request.temperature,
            "max_tokens": request.max_tokens.unwrap_or(4096),
            "stream": request.stream,
        });

        if let Some(system) = system_msg {
            body["system"] = json!(system);
        }
        if anthropic_prompt_cache_enabled() {
            apply_anthropic_cache_breakpoints(&mut body);
        }
        apply_anthropic_eager_tool_streaming(&mut body);

        let response = self
            .http
            .post(&url)
            .header("x-api-key", api_key)
            .header("anthropic-version", "2023-06-01")
            .header("Content-Type", "application/json")
            .json(&body)
            .send()
            .await?;

        self.handle_response(response, LlmProvider::Anthropic).await
    }

    /// Ollama API request
    async fn send_ollama_request(
        &self,
        request: LlmRequest,
        base_url: &str,
    ) -> Result<LlmResponse> {
        let url = format!("{}/api/chat", base_url);
        let model = self.ollama_model_id(&request.model);

        let chat_body = |model: &str| {
            json!({
                "model": model,
                "messages": request.messages.iter().map(|m| json!({
                    "role": m.role,
                    "content": m.content
                })).collect::<Vec<_>>(),
                "options": {
                    "temperature": request.temperature,
                    "top_p": request.top_p,
                },
                "stream": request.stream,
            })
        };

        let response = self
            .http
            .post(&url)
            .header("Content-Type", "application/json")
            .json(&chat_body(&model))
            .send()
            .await?;

        // A configured tag can name a model this Ollama has never pulled —
        // env pins (`OLLAMA_MODEL`, `DEFAULT_LLM_MODEL`) and the cloud-id swap
        // in `ollama_model_id` are both guesses about what is installed. Ollama
        // answers 404 "model ... not found"; recover once by asking the daemon
        // what it actually serves instead of failing the provider outright.
        if response.status().as_u16() == 404 {
            let error_text = read_response_text_limited(response)
                .await
                .unwrap_or_default();
            // A bound run is admitted to one immutable model.  Retrying with
            // whichever local tag happens to be installed would turn a
            // provider error into an unrecorded model substitution, so that
            // recovery is available only to unbound development calls.
            if allow_ollama_model_recovery(
                crate::company_os::model_gateway::active_host_model_binding().is_some(),
            ) {
                if let Some(installed) = self.installed_ollama_chat_model(base_url).await {
                    if installed != model {
                        warn!(
                            requested = %model,
                            installed = %installed,
                            "Ollama model not installed; retrying with installed chat model"
                        );
                        let retry = self
                            .http
                            .post(&url)
                            .header("Content-Type", "application/json")
                            .json(&chat_body(&installed))
                            .send()
                            .await?;
                        return self.handle_response(retry, LlmProvider::Ollama).await;
                    }
                }
            }
            return Err(anyhow!("Ollama model {model} unavailable: {error_text}"));
        }

        self.handle_response(response, LlmProvider::Ollama).await
    }

    /// Largest installed non-embedding chat model reported by `GET /api/tags`,
    /// or `None` when the daemon is unreachable or serves nothing usable.
    async fn installed_ollama_chat_model(&self, base_url: &str) -> Option<String> {
        let url = format!("{}/api/tags", base_url);
        let response = self.http.get(&url).send().await.ok()?;
        let tags: Value = response.json().await.ok()?;
        pick_installed_chat_model(&tags)
    }

    /// Handle HTTP response
    async fn handle_response(
        &self,
        response: Response,
        provider: LlmProvider,
    ) -> Result<LlmResponse> {
        let status = response.status();

        if !status.is_success() {
            let retry_after_ms = retry_after_ms_from_headers(response.headers());
            let error_text = read_response_text_limited(response)
                .await
                .unwrap_or_default();
            return Err(anyhow::Error::new(LlmHttpError {
                status: status.as_u16(),
                body: error_text,
                retry_after_ms,
            }));
        }

        let body = read_response_text_limited(response).await?;
        let json: Value = serde_json::from_str(&body)?;

        match provider {
            LlmProvider::OpenCode => unreachable!("OpenCode uses CLI output"),
            LlmProvider::OpenAi | LlmProvider::Gemini => self.parse_openai_response(json, provider),
            LlmProvider::Anthropic => self.parse_anthropic_response(json),
            LlmProvider::Ollama => self.parse_ollama_response(json),
        }
    }

    fn parse_openai_response(&self, json: Value, provider: LlmProvider) -> Result<LlmResponse> {
        let msg = &json["choices"][0]["message"];
        let mut content = msg["content"].as_str().unwrap_or("").to_string();
        // Free OpenRouter reasoning models (e.g. nvidia/nemotron-*:free) can emit an
        // empty `content` with the answer in `reasoning`; fall back so the worker turn
        // is not silently dropped.
        if content.trim().is_empty() {
            if let Some(reasoning) = msg["reasoning"].as_str().filter(|s| !s.trim().is_empty()) {
                content = reasoning.to_string();
            }
        }

        let model = json["model"].as_str().unwrap_or("unknown").to_string();

        let usage = Usage {
            prompt_tokens: json["usage"]["prompt_tokens"].as_u64().unwrap_or(0) as usize,
            completion_tokens: json["usage"]["completion_tokens"].as_u64().unwrap_or(0) as usize,
            total_tokens: json["usage"]["total_tokens"].as_u64().unwrap_or(0) as usize,
            prompt_tokens_details: PromptTokensDetails::from_openai_usage(&json["usage"]),
        };

        Ok(LlmResponse {
            content,
            model,
            usage,
            provider,
            latency_ms: 0,
        })
    }

    fn parse_anthropic_response(&self, json: Value) -> Result<LlmResponse> {
        let content = json["content"][0]["text"]
            .as_str()
            .unwrap_or("")
            .to_string();

        let model = json["model"].as_str().unwrap_or("unknown").to_string();

        let usage = anthropic_usage(
            &json["usage"],
            json["usage"]["output_tokens"].as_u64().unwrap_or(0) as usize,
        );

        Ok(LlmResponse {
            content,
            model,
            usage,
            provider: LlmProvider::Anthropic,
            latency_ms: 0,
        })
    }

    fn parse_ollama_response(&self, json: Value) -> Result<LlmResponse> {
        let content = json["message"]["content"]
            .as_str()
            .unwrap_or("")
            .to_string();

        let model = json["model"].as_str().unwrap_or("unknown").to_string();

        // Non-streaming Ollama `/api/chat` responses carry the same
        // top-level prompt_eval_count/eval_count fields as the final NDJSON
        // frame of a streamed response (see streaming.rs's
        // ollama_ndjson_events, which extracts the same fields from the same
        // endpoint's `done: true` frame).
        let prompt_tokens = json["prompt_eval_count"].as_u64().unwrap_or(0) as usize;
        let completion_tokens = json["eval_count"].as_u64().unwrap_or(0) as usize;
        let usage = Usage {
            prompt_tokens,
            completion_tokens,
            total_tokens: prompt_tokens + completion_tokens,
            // Ollama reports no prompt-cache split.
            prompt_tokens_details: PromptTokensDetails::default(),
        };

        Ok(LlmResponse {
            content,
            model,
            usage,
            provider: LlmProvider::Ollama,
            latency_ms: 0,
        })
    }

    /// Simple completion helper
    pub async fn complete(&self, prompt: impl Into<String>) -> Result<String> {
        let request = LlmRequest {
            model: self.default_model.clone(),
            messages: vec![Message::user(prompt)],
            ..Default::default()
        };

        let response = self.chat(request).await?;
        Ok(response.content)
    }

    /// Get current metrics
    pub fn metrics(&self) -> MetricsSnapshot {
        self.metrics.get_stats()
    }

    /// Current breaker state for observability.
    pub fn breaker_state(&self) -> (u32, u64) {
        (
            self.breaker_failures.load(Ordering::SeqCst),
            self.breaker_open_until_ms.load(Ordering::SeqCst),
        )
    }

    /// True when breaker is in cooldown window.
    pub fn breaker_is_open_now(&self) -> bool {
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        now_ms < self.breaker_open_until_ms.load(Ordering::SeqCst)
    }

    /// Health check all providers
    pub async fn health_check(&self) -> Vec<(LlmProvider, bool, String)> {
        let mut results = Vec::new();

        for slot in &self.providers {
            let result = match &slot.transport {
                LlmProvider::OpenCode => super::opencode::binary(&slot.base_url)
                    .map(|_| "CLI present, quota unverified".to_owned()),
                LlmProvider::OpenAi => self.check_openai(&slot.api_key, &slot.base_url).await,
                LlmProvider::Gemini => self.check_openai(&slot.api_key, &slot.base_url).await,
                LlmProvider::Anthropic => self.check_anthropic(&slot.api_key, &slot.base_url).await,
                LlmProvider::Ollama => self.check_ollama(&slot.base_url).await,
            };

            results.push((
                slot.transport.clone(),
                result.is_ok(),
                result.unwrap_or_else(|e| format!("{}: {}", slot.label, e)),
            ));
        }

        results
    }

    async fn check_openai(&self, api_key: &str, base_url: &str) -> Result<String> {
        let url = format!("{}/models", base_url);
        let response = self
            .http
            .get(&url)
            .header("Authorization", format!("Bearer {}", api_key))
            .send()
            .await?;

        if response.status().is_success() {
            Ok("OK".to_string())
        } else {
            Err(anyhow!("HTTP {}", response.status()))
        }
    }

    async fn check_anthropic(&self, api_key: &str, base_url: &str) -> Result<String> {
        let url = format!("{}/models", base_url);
        let response = self
            .http
            .get(&url)
            .header("x-api-key", api_key)
            .header("anthropic-version", "2023-06-01")
            .send()
            .await?;

        if response.status().is_success() {
            Ok("OK".to_string())
        } else {
            Err(anyhow!("HTTP {}", response.status()))
        }
    }

    async fn check_ollama(&self, base_url: &str) -> Result<String> {
        let url = format!("{}/api/tags", base_url);
        let response = self.http.get(&url).send().await?;

        if response.status().is_success() {
            Ok("OK".to_string())
        } else {
            Err(anyhow!("HTTP {}", response.status()))
        }
    }

    /// Embed a batch of texts using an OpenAI-compatible `/v1/embeddings` endpoint.
    ///
    /// Tries each provider slot in order and picks the first that supports embeddings
    /// (OpenAI, OpenRouter, xAI — any OpenAI-transport slot).  Anthropic and Ollama are
    /// skipped.  Returns one `Vec<f32>` per input text, in the same order.
    ///
    /// Enable with `HSM_EMBED_BELIEFS=1` and override the model with
    /// `HSM_EMBED_MODEL=text-embedding-3-small` (default).
    pub async fn embed_texts(&self, texts: &[String], model: &str) -> Result<Vec<Vec<f32>>> {
        if texts.is_empty() {
            return Ok(Vec::new());
        }

        // Find the first OpenAI-transport provider (supports /v1/embeddings).
        let slot = self
            .providers
            .iter()
            .find(|s| s.transport == LlmProvider::OpenAi)
            .ok_or_else(|| anyhow!("No OpenAI-compatible provider available for embeddings"))?;

        let url = format!("{}/embeddings", slot.base_url);

        // OpenAI allows up to 2048 inputs; batch conservatively at 256.
        const BATCH: usize = 256;
        let mut all: Vec<Option<Vec<f32>>> = vec![None; texts.len()];

        for (chunk_start, chunk) in texts.chunks(BATCH).enumerate() {
            let body = json!({
                "model": model,
                "input": chunk,
                "encoding_format": "float",
            });
            let resp = self
                .http
                .post(&url)
                .header("Authorization", format!("Bearer {}", slot.api_key))
                .header("Content-Type", "application/json")
                .json(&body)
                .send()
                .await
                .map_err(|e| anyhow!("embed_texts request failed: {e}"))?;

            if !resp.status().is_success() {
                let status = resp.status();
                let text = read_response_text_limited(resp).await.unwrap_or_default();
                return Err(anyhow!("embed_texts HTTP {status}: {text}"));
            }

            let body = read_response_text_limited(resp)
                .await
                .map_err(|e| anyhow!("embed_texts read error: {e}"))?;
            let val: Value =
                serde_json::from_str(&body).map_err(|e| anyhow!("embed_texts parse error: {e}"))?;

            let data = val["data"]
                .as_array()
                .ok_or_else(|| anyhow!("embed_texts: missing 'data' array in response"))?;

            for item in data {
                let idx = item["index"]
                    .as_u64()
                    .ok_or_else(|| anyhow!("embed_texts: missing index field"))?
                    as usize;
                let emb: Vec<f32> = item["embedding"]
                    .as_array()
                    .ok_or_else(|| anyhow!("embed_texts: missing embedding array"))?
                    .iter()
                    .map(|v| v.as_f64().unwrap_or(0.0) as f32)
                    .collect();
                all[chunk_start * BATCH + idx] = Some(emb);
            }
        }

        all.into_iter()
            .enumerate()
            .map(|(i, v)| v.ok_or_else(|| anyhow!("embed_texts: missing embedding for index {i}")))
            .collect()
    }
}

async fn read_response_text_limited(response: Response) -> Result<String> {
    let mut out = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        if out.len().saturating_add(chunk.len()) > MAX_LLM_RESPONSE_BYTES {
            return Err(anyhow!(
                "LLM response body exceeded {} bytes",
                MAX_LLM_RESPONSE_BYTES
            ));
        }
        out.extend_from_slice(&chunk);
    }
    Ok(String::from_utf8_lossy(&out).to_string())
}

/// Choose the model a bare Ollama daemon can actually serve for chat: the
/// largest installed model that is not an embedding/reranking model. Size
/// comes from the tags payload so no name-format heuristics are needed.
fn pick_installed_chat_model(tags: &Value) -> Option<String> {
    let models = tags.get("models")?.as_array()?;
    let mut best: Option<(i64, String)> = None;
    for entry in models {
        let Some(name) = entry.get("name").and_then(Value::as_str) else {
            continue;
        };
        let lowered = name.to_ascii_lowercase();
        if lowered.contains("embed") || lowered.contains("rerank") {
            continue;
        }
        let size = entry.get("size").and_then(Value::as_i64).unwrap_or(0);
        if best.as_ref().is_none_or(|(top, _)| size > *top) {
            best = Some((size, name.to_string()));
        }
    }
    best.map(|(_, name)| name)
}

fn allow_ollama_model_recovery(active_host_binding: bool) -> bool {
    !active_host_binding
}

#[cfg(test)]
mod tests {
    use super::*;

    static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn with_provider_environment<T>(run: impl FnOnce() -> T) -> T {
        let _guard = ENV_LOCK.lock().expect("environment test lock");
        let names = [
            "HSM_AGENT_CHAT_PROVIDER",
            "HSM_LLM_PROVIDER_ORDER",
            "HSM_VLLM_API_KEY",
            "HSM_VLLM_BASE_URL",
            "HSM_VENDOR_CLI_OPENCODE_BIN",
            "HSM_OPENCODE_DATA_HOME",
            "OPENAI_API_KEY",
            "OPENAI_BASE_URL",
        ];
        let previous: Vec<_> = names
            .iter()
            .map(|name| ((*name).to_string(), std::env::var(name).ok()))
            .collect();
        for name in names {
            std::env::remove_var(name);
        }
        let result = run();
        for (name, value) in previous {
            if let Some(value) = value {
                std::env::set_var(name, value);
            } else {
                std::env::remove_var(name);
            }
        }
        result
    }

    #[tokio::test]
    async fn parity_completion_refuses_multiple_configured_providers_before_network() {
        let mut client = LlmClient::openai_compatible_for_test("http://127.0.0.1:1".into());
        client.providers.push(ProviderSlot {
            label: "other",
            transport: LlmProvider::Ollama,
            api_key: String::new(),
            base_url: "http://127.0.0.1:1".into(),
        });
        let error = client.complete_parity("model", "prompt").await.unwrap_err();
        assert_eq!(error.to_string(), "parity_provider_ambiguous");
    }

    #[tokio::test]
    async fn parity_completion_preserves_governed_model_and_provider_policy() {
        let mut client = LlmClient::openai_compatible_for_test("http://127.0.0.1:1".into());
        client.governed_model_policy = Some(GovernedModelPolicy {
            provider: "openrouter".into(),
            model_id: "candidate".into(),
            model_version: "version".into(),
        });
        assert_eq!(
            client
                .complete_parity("different-model", "prompt")
                .await
                .unwrap_err()
                .to_string(),
            "parity_governed_model_refused"
        );
        assert_eq!(
            client
                .complete_parity("candidate", "prompt")
                .await
                .unwrap_err()
                .to_string(),
            "parity_governed_provider_refused"
        );
    }

    #[tokio::test]
    async fn adopted_model_without_gateway_never_reaches_the_stored_endpoint() {
        use crate::company_os::{host_model_binding::HostModelBinding, model_gateway};
        let (url, server) =
            parity_completion::tests::server(200, parity_completion::tests::answer());
        let mut client = LlmClient::openai_compatible_for_test(url);
        let mut binding = HostModelBinding::company_adopted_fallback("candidate").unwrap();
        binding.provider = "ollama".into();
        client.providers[0].label = "ollama";
        let result = model_gateway::with_host_model_binding(
            binding,
            client.chat(LlmRequest {
                model: "candidate".into(),
                ..LlmRequest::default()
            }),
        )
        .await;
        assert_eq!(server.join().unwrap(), 0, "unadmitted provider call");
        assert!(result
            .unwrap_err()
            .to_string()
            .contains("active Company gateway"));
    }

    #[tokio::test]
    async fn parity_completion_refuses_active_host_run_binding() {
        use crate::company_os::host_model_binding::{HostModelBinding, SOURCE_CODEX_HOST};
        let client = LlmClient::openai_compatible_for_test("http://127.0.0.1:1".into());
        let binding = HostModelBinding::host_selected(
            SOURCE_CODEX_HOST,
            "codex",
            "candidate",
            "fixture-attestation",
        )
        .unwrap();
        let error = crate::company_os::model_gateway::with_host_model_binding(
            binding,
            client.complete_parity("candidate", "prompt"),
        )
        .await
        .unwrap_err();
        assert_eq!(error.to_string(), "parity_run_context_unsupported");
    }

    #[tokio::test]
    async fn parity_completion_refuses_governed_reported_model_substitution() {
        let (url, server) =
            parity_completion::tests::server(200, parity_completion::tests::answer());
        let mut client = LlmClient::openai_compatible_for_test(url);
        client.governed_model_policy = Some(GovernedModelPolicy {
            provider: "test".into(),
            model_id: "candidate".into(),
            model_version: "version".into(),
        });
        let result = client.complete_parity("candidate", "prompt").await;
        assert_eq!(server.join().unwrap(), 1);
        assert_eq!(
            result.unwrap_err().to_string(),
            "parity_governed_reported_model_refused"
        );
    }

    #[test]
    fn parity_completion_bypasses_configured_cache() {
        let _lock = ENV_LOCK.lock().unwrap();
        struct Restore(Option<std::ffi::OsString>);
        impl Drop for Restore {
            fn drop(&mut self) {
                match self.0.take() {
                    Some(v) => std::env::set_var("HSM_EVAL_CACHE_DIR", v),
                    None => std::env::remove_var("HSM_EVAL_CACHE_DIR"),
                }
            }
        }
        let _restore = Restore(std::env::var_os("HSM_EVAL_CACHE_DIR"));
        let directory = tempfile::tempdir().unwrap();
        std::env::set_var("HSM_EVAL_CACHE_DIR", directory.path());
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let request = LlmRequest {
                model: "observed-model".into(),
                messages: vec![Message::user("prompt")],
                temperature: 0.0,
                max_tokens: Some(400),
                ..Default::default()
            };
            let cached = LlmResponse {
                content: "stale cached answer".into(),
                model: request.model.clone(),
                usage: Usage::default(),
                provider: LlmProvider::OpenAi,
                latency_ms: 0,
            };
            let cache = crate::llm::eval_cache::EvalCache::at(directory.path(), false).unwrap();
            cache
                .record("openai_compat", &request.model, &request, &cached)
                .await;
            assert_eq!(
                cache
                    .lookup_any(&request.model, &request)
                    .await
                    .unwrap()
                    .content,
                "stale cached answer"
            );
            let (url, server) =
                parity_completion::tests::server(200, parity_completion::tests::answer());
            let client = LlmClient::openai_compatible_for_test(url);
            let result = client.complete_parity(&request.model, "prompt").await;
            let calls = server.join().unwrap();
            assert_eq!(
                calls, 1,
                "parity must perform a real request despite a matching cache"
            );
            let result = result.unwrap();
            assert_eq!(result.response.content, "final answer");
            assert_eq!(result.response.model, "observed-model");
            assert_eq!(result.requested_model, request.model);
        });
    }

    fn test_client() -> LlmClient {
        let provider_router = ProviderGuardrailConfig::default()
            .build_router(["test"])
            .expect("test provider route");
        LlmClient {
            http: Client::new(),
            http_stream: Client::new(),
            providers: Vec::<ProviderSlot>::new(),
            provider_router,
            stream_watchdogs: StreamWatchdogPolicy::default(),
            retry_config: RetryConfig::default(),
            default_model: "test".to_string(),
            opencode_data_home: None,
            governed_model_policy: None,
            metrics: Arc::new(LlmMetrics::default()),
            breaker_failures: Arc::new(AtomicU32::new(0)),
            breaker_open_until_ms: Arc::new(AtomicU64::new(0)),
        }
    }

    #[test]
    fn installed_chat_model_prefers_largest_non_embedding_tag() {
        let tags = json!({"models": [
            {"name": "qwen3-embedding:0.6b", "size": 639_000_000_i64},
            {"name": "dengcao/Qwen3-Reranker-0.6B:Q8_0", "size": 640_000_000_i64},
            {"name": "qwen2.5:1.5b", "size": 986_061_892_i64},
        ]});
        assert_eq!(
            pick_installed_chat_model(&tags).as_deref(),
            Some("qwen2.5:1.5b")
        );
        assert_eq!(pick_installed_chat_model(&json!({"models": []})), None);
        assert_eq!(pick_installed_chat_model(&json!({})), None);
    }

    #[test]
    fn bound_ollama_runs_never_recover_by_substituting_an_installed_tag() {
        assert!(!allow_ollama_model_recovery(true));
        assert!(allow_ollama_model_recovery(false));
    }

    #[test]
    fn operational_clients_preserve_the_full_provider_chain() {
        let mut client = test_client();
        client.providers = vec![
            ProviderSlot {
                label: "openrouter",
                transport: LlmProvider::OpenAi,
                api_key: "test".to_string(),
                base_url: "http://openrouter.invalid".to_string(),
            },
            ProviderSlot {
                label: "ollama",
                transport: LlmProvider::Ollama,
                api_key: String::new(),
                base_url: "http://ollama.invalid".to_string(),
            },
        ];

        assert_eq!(
            client.selected_provider_labels(),
            vec!["openrouter", "ollama"]
        );
        assert_eq!(client.ollama_model_id("openai/gpt-5.2"), "qwen3.5:4b");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn opencode_signed_in_chat_requires_a_connected_profile() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let cli = dir.path().join("opencode");
        std::fs::write(
            &cli,
            r#"#!/bin/sh
set -eu
case "$1" in
  auth)
    test "$2" = list
    if test -f "$XDG_DATA_HOME/connected"; then echo 'OpenCode  test  account'; fi ;;
  models) echo opencode/deepseek-v4.1-flash-free ;;
  run)
    cat >/dev/null
    touch "$(dirname "$0")/ran"
    test "$XDG_DATA_HOME" -ef "$(dirname "$0")"
    test "$HOME" -ef "$PWD"
    test "$HOME" != "$XDG_DATA_HOME"
    echo '{"type":"error","error":{"type":"provider.free-limit","retryAfterMs":9999}}'
    exit 1 ;;
  *) exit 1 ;;
esac
"#,
        )
        .unwrap();
        std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o700)).unwrap();
        let client = with_provider_environment(|| {
            std::env::set_var("HSM_LLM_PROVIDER_ORDER", "opencode");
            std::env::set_var("HSM_VENDOR_CLI_OPENCODE_BIN", &cli);
            std::env::set_var("HSM_OPENCODE_DATA_HOME", dir.path());
            LlmClient::new().unwrap()
        });
        let request = LlmRequest {
            model: "opencode/deepseek-v4.1-flash-free".into(),
            messages: vec![Message::user("synthetic prompt")],
            ..Default::default()
        };
        let error = client.chat(request.clone()).await.unwrap_err();
        assert!(!dir.path().join("ran").exists(), "sent a logged-out prompt");
        assert!(
            error.to_string().contains("OpenCode login required"),
            "{error}"
        );
        std::fs::write(dir.path().join("connected"), "").unwrap();
        let error = client.chat(request).await.unwrap_err();
        assert!(
            error.to_string().contains("Retry after 10 seconds"),
            "{error}"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn opencode_free_chat_uses_only_the_cli_and_checks_its_session() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let cli = dir.path().join("opencode");
        std::fs::write(&cli, r#"#!/bin/sh
set -eu
case "$1" in
  models) test "$2" = --standalone; echo opencode/deepseek-v4.1-flash-free ;;
  run)
    test -z "${OPENAI_API_KEY:-}"
    test "$HOME" -ef "$PWD"
    test "$2" = --standalone
    grep -q 'tool.use' "$HOME/.config/opencode/opencode.json"
    grep -q 'synthetic prompt'
    echo '{"type":"text","sessionID":"ses_test","part":{"text":"answer"}}'
    ;;
  session)
    test "$2" = export
    test "$3" = ses_test
    test "$4" = --standalone
    echo '{"info":{"id":"ses_test","outcome":"succeeded","model":{"providerID":"opencode","id":"deepseek-v4.1-flash-free"},"cost":0},"messages":[{"type":"user"},{"type":"assistant","finish":"stop","model":{"providerID":"opencode","id":"deepseek-v4.1-flash-free"},"cost":0,"tokens":{"input":5,"output":3,"reasoning":2,"cache":{"read":4,"write":1}},"content":[{"type":"reasoning","text":"hidden"},{"type":"text","text":"answer"}]},{"type":"idle","outcome":"succeeded"}]}'
    ;;
  *) exit 1 ;;
esac
"#).unwrap();
        std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o700)).unwrap();
        let client = with_provider_environment(|| {
            std::env::set_var("HSM_LLM_PROVIDER_ORDER", "opencode,openai");
            std::env::set_var("OPENAI_API_KEY", "fixture");
            std::env::set_var("OPENAI_BASE_URL", "http://127.0.0.1:1");
            std::env::set_var("HSM_VENDOR_CLI_OPENCODE_BIN", &cli);
            LlmClient::new().unwrap()
        });
        let request = LlmRequest {
            model: "opencode/deepseek-v4.1-flash-free".into(),
            messages: vec![Message::user("synthetic prompt")],
            ..Default::default()
        };
        let reply = client.chat(request.clone()).await.unwrap();
        assert_eq!(reply.content, "answer");
        assert_eq!(reply.model, request.model);
        assert_eq!(reply.usage.total_tokens, 15);
        let fixture = std::fs::read_to_string(&cli).unwrap();
        std::fs::write(&cli, fixture.replacen("\"cost\":0", "\"cost\":1", 1)).unwrap();
        let error = client.chat(request.clone()).await.unwrap_err();
        assert!(error.to_string().contains("model or cost"), "{error}");
        std::fs::write(
            &cli,
            r#"#!/bin/sh
if [ "$1" = models ]; then echo opencode/deepseek-v4.1-flash-free; exit 0; fi
cat >/dev/null
echo '{"type":"error","error":{"type":"provider.free-limit","status":429,"retryAfterMs":3710000,"message":"private diagnostic"}}'
exit 1
"#,
        )
        .unwrap();
        let error = client.chat(request).await.unwrap_err();
        assert!(error.to_string().contains("quota exhausted"), "{error}");
        assert!(error.to_string().contains("3710"), "{error}");
        assert!(!error.to_string().contains("private diagnostic"));
    }

    #[test]
    fn company_endpoint_aliases_agree_or_refuse_before_dispatch() {
        let local = "http://127.0.0.1:8123/v1";
        for (api, base) in [
            (Some(local), None),
            (Some(""), Some(local)),
            (Some(local), Some("http://127.0.0.1:8123/v1/")),
        ] {
            assert_eq!(resolve_openrouter_endpoint(api, base).unwrap(), local);
        }
        assert!(resolve_openrouter_endpoint(Some(local), Some("https://other.invalid")).is_err());
    }

    #[test]
    fn vllm_provider_uses_the_canonical_openai_compatible_transport() {
        with_provider_environment(|| {
            std::env::set_var("HSM_LLM_PROVIDER_ORDER", "vllm");
            std::env::set_var("HSM_VLLM_BASE_URL", "http://127.0.0.1:8123");
            std::env::set_var("HSM_VLLM_API_KEY", "test-vllm");

            let slots = LlmProvider::slots_from_env();
            assert_eq!(slots.len(), 1);
            assert_eq!(slots[0].label, "vllm");
            assert_eq!(slots[0].transport, LlmProvider::OpenAi);
            assert_eq!(slots[0].api_key, "test-vllm");
            assert_eq!(slots[0].base_url, "http://127.0.0.1:8123/v1");
        });
    }

    #[test]
    fn governed_clients_select_only_the_exact_provider_and_never_rewrite_the_model() {
        let mut client = test_client();
        client.providers = vec![
            ProviderSlot {
                label: "openrouter",
                transport: LlmProvider::OpenAi,
                api_key: "test".to_string(),
                base_url: "http://openrouter.invalid".to_string(),
            },
            ProviderSlot {
                label: "ollama",
                transport: LlmProvider::Ollama,
                api_key: String::new(),
                base_url: "http://ollama.invalid".to_string(),
            },
        ];
        client.governed_model_policy = Some(GovernedModelPolicy {
            provider: "openrouter".to_string(),
            model_id: "openai/gpt-5.2-2026-07-01".to_string(),
            model_version: "2026-07-01".to_string(),
        });

        assert_eq!(client.selected_provider_labels(), vec!["openrouter"]);
        assert_eq!(
            client.ollama_model_id("openai/gpt-5.2-2026-07-01"),
            "openai/gpt-5.2-2026-07-01"
        );
    }

    #[test]
    fn governed_provider_slot_selection_preserves_duplicate_slot_order() {
        let mut client = test_client();
        client.providers = vec![
            ProviderSlot {
                label: "openrouter",
                transport: LlmProvider::OpenAi,
                api_key: "first".to_string(),
                base_url: "http://first-openrouter.invalid".to_string(),
            },
            ProviderSlot {
                label: "ollama",
                transport: LlmProvider::Ollama,
                api_key: String::new(),
                base_url: "http://ollama.invalid".to_string(),
            },
            ProviderSlot {
                label: "openrouter",
                transport: LlmProvider::OpenAi,
                api_key: "second".to_string(),
                base_url: "http://second-openrouter.invalid".to_string(),
            },
        ];
        client.governed_model_policy = Some(GovernedModelPolicy {
            provider: "openrouter".to_string(),
            model_id: "openai/gpt-5.2-2026-07-01".to_string(),
            model_version: "2026-07-01".to_string(),
        });

        let selected: Vec<_> = client
            .selected_provider_indices()
            .into_iter()
            .map(|index| client.providers[index].base_url.as_str())
            .collect();
        assert_eq!(
            selected,
            vec![
                "http://first-openrouter.invalid",
                "http://second-openrouter.invalid"
            ]
        );
    }

    /// Bead `hsm-airflow-primitives-nwy.5`: this call site's hand-rolled
    /// backoff is now the declared [`RetryPolicy`], and this pins the swap as
    /// behaviour-preserving rather than merely plausible.
    ///
    /// The previous implementation was
    /// `min(base * exponential_base^(attempt - 1), max)` over a 0-based
    /// `attempt`, which is the policy's 1-based schedule shifted by one. If
    /// that correspondence ever breaks, provider retry timing changes silently
    /// — a slow, invisible regression — so it is asserted over a matrix rather
    /// than a single case.
    #[test]
    fn retry_backoff_schedules_match() {
        fn previous(config: &RetryConfig, attempt: usize) -> u64 {
            let delay = (config.base_delay_ms as f64
                * config
                    .exponential_base
                    .powi(attempt.saturating_sub(1) as i32)) as u64;
            delay.min(config.max_delay_ms)
        }

        let configs = [
            RetryConfig::default(),
            RetryConfig {
                max_retries: 5,
                base_delay_ms: 250,
                max_delay_ms: 4_000,
                exponential_base: 3.0,
            },
            // Cap reached immediately.
            RetryConfig {
                max_retries: 2,
                base_delay_ms: 10_000,
                max_delay_ms: 1_000,
                exponential_base: 2.0,
            },
            // Flat schedule: no growth at all.
            RetryConfig {
                max_retries: 4,
                base_delay_ms: 500,
                max_delay_ms: 60_000,
                exponential_base: 1.0,
            },
        ];

        for config in configs {
            let mut client = test_client();
            client.retry_config = config.clone();
            // Domain starts at 1: the caller guards with `if attempt > 0`, so
            // attempt 0 is the first try and never asks for a delay. The old
            // function nonetheless returned `base_delay_ms` there (its
            // `saturating_sub(1)` floored at 0), which would have been a full
            // backoff before the first request had it ever been called. The
            // policy returns 0 for attempt 1, which is the correct answer for
            // an input that should not occur.
            for attempt in 1..8_usize {
                assert_eq!(
                    client.calculate_backoff(attempt),
                    previous(&config, attempt),
                    "schedule drifted at attempt {attempt} for {config:?}"
                );
            }
        }
    }

    /// The unreachable input, pinned so the difference above is a decision
    /// rather than an accident.
    #[test]
    fn there_is_no_backoff_before_the_first_attempt() {
        assert_eq!(test_client().calculate_backoff(0), 0);
    }

    /// The one intentional behaviour change, stated so it is not mistaken for
    /// drift: a multiplier below 1.0 used to *shrink* the wait, so a
    /// misconfigured client retried faster the longer a provider stayed down.
    /// The policy clamps it to 1.0, turning that into a flat schedule.
    #[test]
    fn a_shrinking_backoff_is_clamped_flat() {
        let mut client = test_client();
        client.retry_config = RetryConfig {
            max_retries: 3,
            base_delay_ms: 1_000,
            max_delay_ms: 30_000,
            exponential_base: 0.5,
        };
        for attempt in 1..5_usize {
            assert_eq!(
                client.calculate_backoff(attempt),
                1_000,
                "a shrinking multiplier must flatten, never accelerate retries"
            );
        }
    }

    #[test]
    fn test_message_creation() {
        let user_msg = Message::user("Hello");
        assert_eq!(user_msg.role, "user");
        assert_eq!(user_msg.content, "Hello");

        let sys_msg = Message::system("You are a helpful assistant");
        assert_eq!(sys_msg.role, "system");
    }

    #[test]
    fn test_retry_backoff() {
        let client = test_client();

        assert_eq!(client.calculate_backoff(1), 1000);
        assert_eq!(client.calculate_backoff(2), 2000);
        assert_eq!(client.calculate_backoff(3), 4000);
        assert_eq!(client.calculate_backoff(10), 30000); // capped at max
    }

    #[test]
    fn test_breaker_state_accessor() {
        let client = test_client();
        client.breaker_failures.store(3, Ordering::SeqCst);
        client.breaker_open_until_ms.store(12345, Ordering::SeqCst);
        let (fails, open_until) = client.breaker_state();
        assert_eq!(fails, 3);
        assert_eq!(open_until, 12345);
    }

    #[test]
    fn anthropic_cache_breakpoints_mark_system_and_the_end_of_stable_history() {
        let mut body = json!({
            "system": "stable prompt",
            "messages": [
                {"role": "user", "content": "q1"},
                {"role": "assistant", "content": "a1"},
                {"role": "user", "content": "context\n\n## Latest message\nq2"}
            ]
        });

        apply_anthropic_cache_breakpoints(&mut body);

        let marker = json!({"type": "ephemeral"});
        assert_eq!(body["system"][0]["text"], "stable prompt");
        assert_eq!(body["system"][0]["cache_control"], marker);
        assert_eq!(body["messages"][1]["content"][0]["text"], "a1");
        assert_eq!(body["messages"][1]["content"][0]["cache_control"], marker);
        assert!(
            body["messages"][2]["content"].is_string(),
            "the per-turn latest message stays after the breakpoint"
        );
    }

    #[tokio::test]
    async fn unscoped_stream_meter_preserves_terminal_usage() {
        let usage = Usage {
            prompt_tokens: 3,
            completion_tokens: 5,
            total_tokens: 8,
            ..Default::default()
        };
        let source: LlmEventStream = Box::pin(futures_util::stream::iter(vec![Ok(
            crate::llm::streaming::LlmStreamEvent::Done {
                model: "test".to_owned(),
                usage: Some(usage.clone()),
                provider: LlmProvider::OpenAi,
            },
        )]));
        let mut metered = meter_company_stream(source, None, Instant::now());
        let event = metered
            .next()
            .await
            .expect("terminal event")
            .expect("metered event");
        match event {
            crate::llm::streaming::LlmStreamEvent::Done {
                usage: Some(observed),
                ..
            } => assert_eq!(observed.total_tokens, usage.total_tokens),
            other => panic!("unexpected event: {other:?}"),
        }
        assert!(metered.next().await.is_none());
    }

    #[test]
    fn clones_share_metrics_and_circuit_breaker_state() {
        let client = test_client();
        let runtime_client = client.clone();

        client.breaker_failures.store(3, Ordering::SeqCst);
        client.breaker_open_until_ms.store(12345, Ordering::SeqCst);
        client.metrics.requests_total.store(7, Ordering::SeqCst);

        assert_eq!(runtime_client.breaker_state(), (3, 12345));
        assert_eq!(runtime_client.metrics().requests_total, 7);
    }

    #[test]
    fn test_llm_http_error_in_chain_for_retry_policy() {
        let e = anyhow::Error::new(LlmHttpError {
            status: 429,
            body: "{\"error\":\"quota\"}".to_string(),
            retry_after_ms: None,
        });
        let he = root_http_err(&e).expect("root http");
        assert!(he.is_client_error());
        assert_eq!(he.status, 429);
    }

    #[test]
    fn root_http_err_finds_llm_http_under_context() {
        let inner = anyhow::Error::new(LlmHttpError {
            status: 429,
            body: "{}".into(),
            retry_after_ms: None,
        });
        let e: anyhow::Error = inner.context("outer wrap");
        let he = root_http_err(&e).expect("nested");
        assert!(he.is_client_error());
        assert_eq!(he.status, 429);
    }

    #[test]
    fn retry_after_header_parses_seconds_and_rejects_garbage() {
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(reqwest::header::RETRY_AFTER, "2".parse().unwrap());
        assert_eq!(retry_after_ms_from_headers(&headers), Some(2000));
        headers.insert(reqwest::header::RETRY_AFTER, "1.5".parse().unwrap());
        assert_eq!(retry_after_ms_from_headers(&headers), Some(1500));
        headers.insert(
            reqwest::header::RETRY_AFTER,
            "not-a-duration".parse().unwrap(),
        );
        assert_eq!(retry_after_ms_from_headers(&headers), None);
        headers.remove(reqwest::header::RETRY_AFTER);
        assert_eq!(retry_after_ms_from_headers(&headers), None);
    }

    #[test]
    fn retry_after_floors_backoff_and_is_capped() {
        assert_eq!(effective_retry_delay(1000, Some(2500), 30_000), 2500);
        assert_eq!(effective_retry_delay(4000, Some(2500), 30_000), 4000);
        assert_eq!(effective_retry_delay(1000, Some(600_000), 30_000), 30_000);
        assert_eq!(effective_retry_delay(1000, None, 30_000), 1000);
    }

    #[test]
    fn retry_jitter_stays_within_half_to_one_and_a_half_and_under_the_cap() {
        for _ in 0..200 {
            let delay = jittered_retry_delay(1000, 30_000);
            assert!(
                (500..1500).contains(&delay),
                "delay {delay} out of jitter band"
            );
            assert!(jittered_retry_delay(40_000, 30_000) <= 30_000);
        }
        assert_eq!(jittered_retry_delay(0, 30_000), 0);
    }
}
