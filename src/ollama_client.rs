//! Ollama LLM Client with latency budgeting and request batching.
//!
//! This module provides:
//! - Actual Ollama API calls with configurable timeout
//! - Cloud routing for OpenRouter ids (vendor-namespaced or `:free`); Ollama-hosted
//!   `-cloud` tags stay on the local Ollama daemon unless explicitly translated
//! - Request batching for efficiency
//! - Latency budget enforcement with fallback

use futures_util::StreamExt;
#[cfg(feature = "ollama-provider")]
use ollama_rs::generation::chat::request::ChatMessageRequest;
#[cfg(feature = "ollama-provider")]
use ollama_rs::generation::chat::{ChatMessage, MessageRole};
#[cfg(feature = "ollama-provider")]
use ollama_rs::generation::completion::request::GenerationRequest;
#[cfg(feature = "ollama-provider")]
use ollama_rs::Ollama;
use reqwest::redirect::Policy as RedirectPolicy;
use serde_json::json;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use tokio::sync::{Mutex, RwLock};
#[cfg(feature = "ollama-provider")]
use tokio::time::Instant;
use tokio::time::{timeout, Duration};
use uuid::Uuid;

const CLOUD_CHAT_MAX_RESPONSE_BYTES: usize = 8 * 1024 * 1024;
const CLOUD_CHAT_TIMEOUT_SECS: u64 = 120;

/// Configuration for Ollama client
#[derive(Clone, Debug)]
pub struct OllamaConfig {
    /// Host address for Ollama server
    pub host: String,
    /// Port for Ollama server
    pub port: u16,
    /// Model to use
    pub model: String,
    /// Latency budget per request in milliseconds
    pub latency_budget_ms: u64,
    /// Whether to use request batching
    pub enable_batching: bool,
    /// Batch size for batched requests
    pub batch_size: usize,
    /// Batch timeout in milliseconds (max time to wait for batch to fill)
    pub batch_timeout_ms: u64,
    /// Temperature for generation
    pub temperature: f64,
    /// Maximum tokens to generate
    pub max_tokens: u32,
}

/// Whether this binary can call a local Ollama daemon at all.
pub(crate) const LOCAL_OLLAMA_COMPILED: bool = cfg!(feature = "ollama-provider");

fn latency_budget_ms_from_env(default_ms: u64) -> u64 {
    latency_budget_ms(
        std::env::var("OLLAMA_LATENCY_BUDGET_MS").ok().as_deref(),
        default_ms,
    )
}

/// An out-of-range budget is clamped, never replaced by the default: asking for
/// more than the maximum must not silently give the caller 60 seconds.
fn latency_budget_ms(configured: Option<&str>, default_ms: u64) -> u64 {
    configured
        .and_then(|s| s.trim().parse::<u64>().ok())
        .map_or(default_ms, |n| n.clamp(5_000, 900_000))
}

impl Default for OllamaConfig {
    fn default() -> Self {
        // `OLLAMA_HOST` is frequently set as `http://127.0.0.1:11434` (includes port),
        // and sometimes as `.../v1` (OpenAI-compat base). Normalize it so the rest of the
        // code can rely on `host` sans port/path + explicit `port`.
        let raw_host =
            std::env::var("OLLAMA_HOST").unwrap_or_else(|_| "http://localhost".to_string());
        let raw_port = std::env::var("OLLAMA_PORT")
            .ok()
            .and_then(|p| p.parse().ok())
            .unwrap_or(11434);
        let (host, port) = normalize_ollama_host_port(&raw_host, raw_port);

        Self {
            host,
            port,
            model: std::env::var("HSM_AGENT_CHAT_MODEL")
                .or_else(|_| std::env::var("OLLAMA_MODEL"))
                .unwrap_or_else(|_| crate::model_config::defaults::OLLAMA_CLOUD_CODER.to_string()),
            latency_budget_ms: latency_budget_ms_from_env(60_000),
            enable_batching: false,
            batch_size: 4,
            batch_timeout_ms: 100,
            temperature: 0.7,
            max_tokens: std::env::var("HSM_OLLAMA_MAX_TOKENS")
                .ok()
                .and_then(|s| s.trim().parse::<u32>().ok())
                .filter(|&n| (256..=8192).contains(&n))
                .unwrap_or(1024),
        }
    }
}

fn normalize_ollama_host_port(host: &str, default_port: u16) -> (String, u16) {
    // Accept:
    // - `http://localhost`
    // - `http://localhost:11434`
    // - `localhost:11434`
    // - `http://localhost:11434/v1` (strip `/v1`)
    // Returns `(host_without_port_or_path, port)`.
    let mut h = host.trim().trim_end_matches('/').to_string();
    if h.ends_with("/v1") {
        h.truncate(h.len().saturating_sub(3));
        h = h.trim_end_matches('/').to_string();
    }

    let (scheme, rest) = if let Some((s, r)) = h.split_once("://") {
        (Some(s), r)
    } else {
        (None, h.as_str())
    };

    // Remove any path component.
    let authority = rest.split('/').next().unwrap_or(rest);

    // Parse optional `:port` on the authority (simple IPv4/hostname handling).
    if let Some((host_part, port_part)) = authority.rsplit_once(':') {
        if let Ok(port) = port_part.parse::<u16>() {
            let host_no_port = match scheme {
                Some(s) => format!("{}://{}", s, host_part),
                None => format!("http://{}", host_part),
            };
            return (host_no_port, port);
        }
    }

    let host_no_port = match scheme {
        Some(s) => format!("{}://{}", s, authority),
        None => format!("http://{}", authority),
    };
    (host_no_port, default_port)
}

/// Resolve the model name from the provider-neutral environment contract.
///
/// Kept as a compatibility re-export; new callers should use
/// [`crate::model_config::resolve_model_from_env`] directly.
pub use crate::model_config::resolve_model_from_env;

impl OllamaConfig {
    /// Detect the best available model from Ollama.
    /// Preference order:
    /// - `OLLAMA_MODEL` if explicitly set (and not `auto`)
    /// - best available chat/instruct model (skips embedding-only models)
    /// - `"llama3.2"` fallback
    pub async fn detect_model(host: &str, port: u16) -> String {
        // If user explicitly set a model, use it
        if let Ok(model) = std::env::var("OLLAMA_MODEL") {
            if model != "auto" {
                return model;
            }
        }

        fn is_embedding_model(name: &str) -> bool {
            let n = name.to_ascii_lowercase();
            // Common embedding models in Ollama model registries.
            n.contains("embed")
                || n.contains("embedding")
                || n.contains("text-embedding")
                || n.contains("nomic-embed")
                || n.contains("bge-") && n.contains("embed")
                || n.contains("gte-") && n.contains("embed")
                || n.contains("e5-") && n.contains("embed")
                || n.contains("snowflake-arctic-embed")
                || n.contains("mxbai-embed")
        }

        // Parse a parameter count like `7B`, `1.5B`, `500M` (from either model name or Ollama tags metadata).
        // Returns value in "billions of parameters" (B).
        fn parse_param_count_b(name_or_size: &str) -> Option<f64> {
            let lower = name_or_size.to_ascii_lowercase();
            let bytes = lower.as_bytes();
            let mut i = 0usize;
            while i < bytes.len() {
                let c = bytes[i];
                if !(c as char).is_ascii_digit() {
                    i += 1;
                    continue;
                }

                // Parse number with optional decimal point.
                let start = i;
                i += 1;
                while i < bytes.len() {
                    let ch = bytes[i] as char;
                    if ch.is_ascii_digit() || ch == '.' {
                        i += 1;
                    } else {
                        break;
                    }
                }
                if i >= bytes.len() {
                    break;
                }

                let unit = bytes[i] as char;
                if unit != 'b' && unit != 'm' {
                    continue;
                }

                // Avoid matching substrings inside words (very rough boundary check).
                if start > 0 {
                    let prev = bytes[start - 1] as char;
                    if prev.is_ascii_alphabetic() {
                        continue;
                    }
                }

                let num_str = &lower[start..i];
                let num = num_str.parse::<f64>().ok()?;
                return match unit {
                    'b' => Some(num),
                    'm' => Some(num / 1000.0),
                    _ => None,
                };
            }
            None
        }

        fn model_score(name: &str) -> i64 {
            let n = name.to_ascii_lowercase();
            let mut score: i64 = 0;

            // Strong priors for common high-quality chat families.
            // (Order matters only via score magnitudes.)
            if n.contains("llama3.3") {
                score += 8000;
            } else if n.contains("llama3.2") {
                score += 7000;
            } else if n.contains("llama3.1") {
                score += 6500;
            } else if n.contains("llama3") {
                score += 6000;
            } else if n.contains("qwen3") {
                score += 5800;
            } else if n.contains("qwen2.5") {
                score += 5600;
            } else if n.contains("mistral") {
                score += 5200;
            } else if n.contains("mixtral") || n.contains("deepseek") {
                score += 5400;
            } else if n.contains("gemma") {
                score += 5000;
            }

            // Prefer instruct/chat tuned variants.
            if n.contains("instruct") || n.contains("chat") || n.contains("-it") {
                score += 600;
            }
            if n.contains("coder") {
                score += 150;
            }

            // Deprioritize multimodal/vision for text-only chat surfaces like Telegram.
            if n.contains("llava") || n.contains("vision") {
                score -= 200;
            }

            // Prefer larger models when detectable from name.
            if let Some(params_b) = parse_param_count_b(name) {
                score += (params_b * 100.0) as i64;
                if params_b < 1.0 {
                    score -= 400;
                }
            }

            score
        }

        let (norm_host, norm_port) = normalize_ollama_host_port(host, port);
        let url = format!("{}:{}/api/tags", norm_host, norm_port);
        match reqwest::get(&url).await {
            Ok(resp) => {
                if let Ok(json) = resp.json::<serde_json::Value>().await {
                    if let Some(models) = json.get("models").and_then(|m| m.as_array()) {
                        #[derive(Clone)]
                        struct Candidate {
                            name: String,
                            size_bytes: Option<u64>,
                            params_b: Option<f64>,
                            score: i64,
                        }

                        let mut candidates: Vec<Candidate> = models
                            .iter()
                            .filter_map(|m| {
                                let name = m.get("name")?.as_str()?.to_string();
                                if is_embedding_model(&name) {
                                    return None;
                                }
                                let size_bytes = m.get("size").and_then(|s| s.as_u64());
                                let params_b = m
                                    .get("details")
                                    .and_then(|d| d.get("parameter_size"))
                                    .and_then(|p| p.as_str())
                                    .and_then(parse_param_count_b)
                                    .or_else(|| parse_param_count_b(&name));
                                let score = model_score(&name);
                                Some(Candidate {
                                    name,
                                    size_bytes,
                                    params_b,
                                    score,
                                })
                            })
                            .collect();

                        if !candidates.is_empty() {
                            // Prefer the largest installed chat model, then best chat heuristics.
                            candidates.sort_by(|a, b| {
                                b.params_b
                                    .partial_cmp(&a.params_b)
                                    .unwrap_or(std::cmp::Ordering::Equal)
                                    .then_with(|| b.size_bytes.cmp(&a.size_bytes))
                                    .then_with(|| b.score.cmp(&a.score))
                                    .then_with(|| a.name.cmp(&b.name))
                            });
                            let chosen = candidates[0].name.clone();
                            eprintln!("[HSM-II] Auto-detected Ollama chat model: {}", chosen);
                            return chosen;
                        }
                    }
                }
                eprintln!(
                    "[HSM-II] No suitable chat models found in Ollama. Run: ollama pull {}",
                    crate::model_config::defaults::LOCAL_DETECT_FALLBACK
                );
                eprintln!("[HSM-II] Or import: ./scripts/import_qwen9b.sh");
                crate::model_config::defaults::LOCAL_DETECT_FALLBACK.to_string()
            }
            Err(_) => {
                eprintln!(
                    "[HSM-II] Cannot reach Ollama at {}:{}. Is it running?",
                    host, port
                );
                crate::model_config::defaults::LOCAL_DETECT_FALLBACK.to_string()
            }
        }
    }
}

/// OpenRouter / OpenAI-compatible endpoint for one cloud-routed call.
struct CloudConfig {
    base_url: String,
    api_key: String,
    model_id: String,
}

/// Public re-export for use by model-routing logic outside this module.
pub fn is_cloud_model_pub(model: &str) -> bool {
    is_cloud_model(model)
}

/// Wire model id for an OpenRouter call.
///
/// A Company-adopted id namespaces the provider (`openrouter/<vendor>/<model>`),
/// but OpenRouter's API addresses vendor models bare (`<vendor>/<model>`) and
/// 400s on the prefixed form. Strip the prefix ONLY when the remainder is still
/// vendor-namespaced; OpenRouter's own meta-models (`openrouter/free`,
/// `openrouter/auto`) are real ids that must be sent unchanged.
///
/// This is the exact inverse of the allowance in
/// [`host_bound_reported_model_matches`], which already accepts a provider
/// reporting the stripped id against an `openrouter/`-prefixed binding.
fn openrouter_wire_model_id(model: &str) -> String {
    model
        .strip_prefix("openrouter/")
        .filter(|rest| rest.contains('/'))
        .unwrap_or(model)
        .to_string()
}

/// Company OS names a local model `ollama/<tag>`; the daemon knows only `<tag>`
/// and answers 404 to the prefixed form.
#[cfg(any(feature = "ollama-provider", test))]
fn ollama_wire_model_id(model: &str) -> &str {
    model.strip_prefix("ollama/").unwrap_or(model)
}

/// Vendor namespaces that mark an OpenRouter model id. Shared by cloud routing
/// and host-binding validation so the two can never disagree about which ids
/// leave the machine.
const CLOUD_VENDOR_NAMESPACES: &[&str] = &[
    "openrouter/",
    "openai/",
    "anthropic/",
    "google/",
    "meta-llama/",
    "mistralai/",
    "moonshotai/",
    "nvidia/",
    "deepseek/",
    "x-ai/",
];

/// Ids only a cloud endpoint can serve: vendor-namespaced OpenRouter ids and
/// the OpenRouter-only `:free` tier. Ollama-hosted `-cloud` tags are excluded —
/// the local Ollama daemon serves those itself.
fn requires_cloud_route(model: &str) -> bool {
    let m = model.to_lowercase();
    m.ends_with(":free") || CLOUD_VENDOR_NAMESPACES.iter().any(|ns| m.starts_with(ns))
}

/// Ollama-hosted cloud tags (`qwen3-coder:480b-cloud`, `kimi-k2.6:cloud`). The
/// local Ollama daemon runs them on ollama.com after `ollama signin`. They are
/// Ollama ids, not OpenRouter ids: OpenRouter lists the same weights under other
/// names (`qwen/qwen3-coder`) and rejects the tag.
fn is_ollama_cloud_tag(model: &str) -> bool {
    let m = model.to_lowercase();
    !requires_cloud_route(&m) && (m.contains(":cloud") || m.contains("-cloud"))
}

/// The id a cloud-routed call for `model` is sent as, or `None` when the
/// OpenRouter/OpenAI-compatible route must not serve it.
///
/// `bound_provider` is the active host binding's provider. A binding owns the
/// exact model identity, so the legacy ambient `CLOUD_MODEL_ID` override
/// (`cloud_model_id`) applies only to unbound calls.
///
/// An Ollama-hosted cloud tag takes the cloud route only when something
/// explicit maps it there: a `CLOUD_MODEL_ID` translation (e.g.
/// `qwen/qwen3-coder`), or a binding whose provider is `openrouter` (the
/// binding names that transport; a company-adopted tag is bound to `ollama`,
/// see `HostModelBinding::company_adopted_fallback`).
/// Otherwise it stays with the Ollama daemon that serves it: sent verbatim,
/// OpenRouter only returns an error, and chat()/generate() never reach Ollama.
fn cloud_wire_model_id(
    model: &str,
    bound_provider: Option<&str>,
    cloud_model_id: Option<String>,
) -> Option<String> {
    let requested = match bound_provider {
        Some(_) => model.to_string(),
        None => cloud_model_id.unwrap_or_else(|| model.to_string()),
    };
    let wire_model_id = openrouter_wire_model_id(&requested);
    let bound_to_openrouter =
        bound_provider.is_some_and(|provider| provider.trim().eq_ignore_ascii_case("openrouter"));
    if is_ollama_cloud_tag(&wire_model_id) && !bound_to_openrouter {
        return None;
    }
    Some(wire_model_id)
}

fn is_cloud_model(model: &str) -> bool {
    let m = model.to_lowercase();
    // `:free` is an OpenRouter-only tier suffix; no local Ollama tag uses it.
    // A bare `/` is NOT sufficient — locally installed Ollama models can be
    // registry-namespaced (e.g. `dengcao/Qwen3-Reranker-0.6B:Q8_0`).
    requires_cloud_route(&m)
        || m.contains(":cloud")
        || m.contains("-cloud")
        || m == "qwencoder:480b-cloud"
        || m == "qwen3-coder:480b-cloud"
}

/// Prompt text bytes of one chat call, for token-count calibration.
fn chat_prompt_bytes(system_prompt: &str, user_message: &str, history: &[ChatTurn]) -> usize {
    system_prompt.len()
        + user_message.len()
        + history
            .iter()
            .map(|turn| turn.user.len() + turn.assistant.len())
            .sum::<usize>()
}

/// Where an [`OllamaClient`] call for a model would go right now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelRoute {
    /// OpenRouter or OpenAI-compatible endpoint, sent as `wire_model_id`
    /// (which `CLOUD_MODEL_ID` may override).
    Cloud { wire_model_id: String },
    /// Cloud-only id with no usable cloud route (no OPENROUTER_API_KEY, no
    /// OPENAI_API_KEY + OPENAI_BASE_URL, or a Company OS binding/budget
    /// refusal). Calls would fall through to local Ollama, which cannot serve it.
    CloudUnavailable,
    /// Local Ollama daemon, including Ollama-hosted `-cloud` tags.
    Ollama,
}

/// Resolve the route for `model` before the first request, so a UI can report
/// a missing credential at selection time instead of after a failed call.
pub fn model_route(model: &str) -> ModelRoute {
    classify_model_route(model, get_cloud_config(model).map(|c| c.model_id))
}

fn classify_model_route(model: &str, cloud_wire_model_id: Option<String>) -> ModelRoute {
    match cloud_wire_model_id {
        Some(wire_model_id) => ModelRoute::Cloud { wire_model_id },
        None if requires_cloud_route(model) => ModelRoute::CloudUnavailable,
        None => ModelRoute::Ollama,
    }
}

fn get_cloud_config(model: &str) -> Option<CloudConfig> {
    if !is_cloud_model(model) {
        return None;
    }
    // An admitted host binding owns the exact model identity for this call.
    // Do not let the process-wide CLOUD_MODEL_ID override (or an accidental
    // caller model) redirect a bound turn to a different OpenRouter model.
    let active_binding = crate::company_os::model_gateway::active_host_model_binding();
    if let Some(binding) = active_binding.as_ref() {
        binding.validate_for_event().ok()?;
        if binding.effective_model != model {
            return None;
        }
    }
    let default_model_id = cloud_wire_model_id(
        model,
        active_binding
            .as_ref()
            .map(|binding| binding.provider.as_str()),
        std::env::var("CLOUD_MODEL_ID").ok(),
    )?;

    // Company OS model gateway: scoped OpenRouter (platform key vs BYO vault key).
    if let Some(g) = crate::company_os::model_gateway::peek_active() {
        if let Err(e) = crate::company_os::model_gateway::assert_tokens_per_run_before_llm_call() {
            tracing::warn!(target: "hsm_llm_gateway", "{e}");
            return None;
        }
        let key = g.openrouter_api_key.as_deref()?.trim();
        if key.is_empty() {
            return None;
        }
        return Some(CloudConfig {
            base_url: g.openrouter_base_url,
            api_key: key.to_owned(),
            model_id: default_model_id,
        });
    }

    // OpenRouter: preferred when OPENROUTER_API_KEY is set
    if let Ok(api_key) = std::env::var("OPENROUTER_API_KEY") {
        if !api_key.is_empty() {
            let base_url = crate::llm::client::openrouter_endpoint().ok()?;
            return Some(CloudConfig {
                base_url: base_url.trim_end_matches('/').to_string(),
                api_key,
                model_id: default_model_id,
            });
        }
    }
    // Fallback: OpenAI-compat endpoint (user can point to OpenRouter/Groq/etc)
    if let (Ok(api_key), Ok(base_url)) = (
        std::env::var("OPENAI_API_KEY"),
        std::env::var("OPENAI_BASE_URL"),
    ) {
        if !api_key.is_empty() && !base_url.is_empty() {
            return Some(CloudConfig {
                base_url: base_url.trim_end_matches('/').to_string(),
                api_key,
                model_id: default_model_id,
            });
        }
    }
    None
}

async fn call_cloud_chat(
    config: &CloudConfig,
    messages: Vec<serde_json::Value>,
    temperature: f64,
    max_tokens: u32,
) -> Result<LlmResult, String> {
    use std::time::Instant;
    let start = Instant::now();
    let provider = crate::company_os::model_gateway::active_host_model_binding()
        .map(|binding| binding.provider)
        .unwrap_or_else(|| "openrouter".to_string());
    let prompt_bytes: usize = messages
        .iter()
        .map(|message| message["content"].as_str().map_or(0, str::len))
        .sum();
    let projected_usage = crate::company_os::model_gateway::ProjectedUsage::new(
        hsm_agent_context::TokenCounter::count_bytes(
            &*crate::llm::token_counting::counter_for_model(&config.model_id),
            prompt_bytes,
        ) as u64,
        Some(u64::from(max_tokens)),
    );
    let distributed_lease = crate::company_os::model_gateway::acquire_active_provider_capacity(
        &provider,
        &config.model_id,
        projected_usage,
    )
    .await?;

    let url = crate::tools::security::validate_outbound_url(&format!(
        "{}/chat/completions",
        config.base_url
    ))?;
    let mut body = json!({
        "model": config.model_id,
        "messages": messages,
        "temperature": temperature,
        "max_tokens": max_tokens,
    });
    if let Some(marker) = crate::company_os::model_gateway::openrouter_prompt_cache_marker(
        &config.base_url,
        &config.model_id,
    ) {
        body["cache_control"] = marker;
    }

    let client = reqwest::Client::builder()
        .redirect(RedirectPolicy::none())
        .timeout(Duration::from_secs(CLOUD_CHAT_TIMEOUT_SECS))
        .build()
        .map_err(|e| e.to_string())?;
    let response = client
        .post(url)
        .header("Authorization", format!("Bearer {}", config.api_key))
        .header("Content-Type", "application/json")
        .json(&body)
        .send()
        .await
        .map_err(|e| e.to_string())?;

    if !response.status().is_success() {
        let status = response.status();
        let text = read_response_capped(response, CLOUD_CHAT_MAX_RESPONSE_BYTES)
            .await
            .unwrap_or_default();
        return Err(format!("HTTP {}: {}", status, text));
    }

    let body = read_response_capped(response, CLOUD_CHAT_MAX_RESPONSE_BYTES).await?;
    let json: serde_json::Value = serde_json::from_str(&body).map_err(|e| e.to_string())?;
    if let Some(binding) = crate::company_os::model_gateway::active_host_model_binding() {
        binding
            .validate_for_event()
            .map_err(|error| format!("host model binding refused after cloud response: {error}"))?;
        let reported = json["model"].as_str().unwrap_or("").trim();
        if reported.is_empty() || reported.eq_ignore_ascii_case("unknown") {
            return Err("host-bound cloud provider did not report a usable model identity".into());
        }
        if !host_bound_reported_model_matches(&binding, reported) {
            return Err(format!(
                "host-bound cloud provider reported a contradictory model (reported={reported:?}, effective={:?})",
                binding.effective_model
            ));
        }
    }
    let content = json["choices"][0]["message"]["content"]
        .as_str()
        .unwrap_or("")
        .to_string();
    let reasoning_details = json["choices"][0]["message"]["reasoning_details"]
        .as_array()
        .filter(|details| !details.is_empty())
        .map(|details| serde_json::Value::Array(details.clone()));
    if reasoning_details.is_none()
        && json["choices"][0]["message"]["reasoning"]
            .as_str()
            .is_some_and(|reasoning| !reasoning.trim().is_empty())
    {
        // Reasoning text without replayable blocks cannot be passed back
        // verbatim; surface it so a silent loss of continuity is visible.
        tracing::warn!(
            target: "hsm.harness.llm",
            model = %config.model_id,
            "provider returned reasoning without reasoning_details; it will not be replayed"
        );
    }
    let provider_finished = json["choices"][0]["finish_reason"]
        .as_str()
        .is_some_and(|reason| !reason.trim().is_empty());
    if !provider_finished {
        // An HTTP 200 with no finish_reason is the provider reporting failure
        // in the body (upstream error, moderation, exhausted routing). Without
        // this the caller only sees "no complete bounded response" and cannot
        // tell a refusal from an outage. Log the provider's own diagnostic
        // fields only — never the generated content, which is untrusted.
        tracing::warn!(
            target: "hsm.harness.llm",
            model = %config.model_id,
            keys = %json.as_object().map(|o| o.keys().cloned().collect::<Vec<_>>().join(",")).unwrap_or_default(),
            error = %json["error"].to_string().chars().take(400).collect::<String>(),
            choice_error = %json["choices"][0]["error"].to_string().chars().take(400).collect::<String>(),
            native_finish = %json["choices"][0]["native_finish_reason"],
            content_len = content.len(),
            "cloud provider returned 200 without a finish_reason"
        );
    }
    let prompt_tokens = json["usage"]["prompt_tokens"]
        .as_u64()
        .or_else(|| json["usage"]["input_tokens"].as_u64())
        .map(|value| value as usize);
    let completion_tokens = json["usage"]["completion_tokens"]
        .as_u64()
        .or_else(|| json["usage"]["output_tokens"].as_u64())
        .map(|value| value as usize);
    let total_tokens = json["usage"]["total_tokens"]
        .as_u64()
        .map(|value| value as usize);
    let eval_count = completion_tokens.unwrap_or(0);
    let latency = start.elapsed().as_millis() as u64;

    let usage = json["usage"].clone();
    let cost_top = json
        .get("total_cost")
        .and_then(|v| v.as_f64())
        .or_else(|| json.get("cost").and_then(|v| v.as_f64()));
    if let Some(lease) = distributed_lease.as_ref() {
        let accounted_tokens = total_tokens.unwrap_or_else(|| {
            prompt_tokens
                .unwrap_or(0)
                .saturating_add(completion_tokens.unwrap_or(0))
        });
        let budget_result =
            crate::company_os::model_gateway::charge_active_provider_response_budget(
                &lease.response_budget_key(),
                accounted_tokens,
                latency,
                cost_top,
            )
            .await;
        let release_result = lease.release().await;
        budget_result?;
        release_result?;
    }
    crate::company_os::model_gateway::log_from_active_response(
        &config.model_id,
        latency,
        &usage,
        cost_top,
    );

    Ok(LlmResult {
        text: content,
        latency_ms: latency,
        tokens_generated: eval_count,
        prompt_tokens,
        completion_tokens,
        total_tokens,
        cost_usd: cost_top,
        cached: false,
        timed_out: false,
        provider_finished,
        reasoning_details,
    })
}

async fn read_response_capped(
    response: reqwest::Response,
    max_bytes: usize,
) -> Result<String, String> {
    let mut stream = response.bytes_stream();
    let mut out: Vec<u8> = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| e.to_string())?;
        if out.len().saturating_add(chunk.len()) > max_bytes {
            return Err(format!("response body exceeds {max_bytes} bytes"));
        }
        out.extend_from_slice(&chunk);
    }
    String::from_utf8(out).map_err(|e| e.to_string())
}

/// The id [`try_cloud_chat_env`] sends: the caller's override, else the id its
/// endpoint config resolved, normalized by [`cloud_wire_model_id`] like every
/// other cloud call. `None` declines the call: an Ollama-hosted cloud tag can
/// arrive here from `DEFAULT_LLM_MODEL=$OLLAMA_MODEL` (the unified harness's
/// Ollama eval profile) or `RALPH_OPENROUTER_MODEL`, OpenRouter has no such
/// id, and the caller's Ollama fallback serves it instead.
fn env_cloud_chat_model_id(
    resolved_model_id: String,
    model_id_override: Option<&str>,
    bound_provider: Option<&str>,
) -> Option<String> {
    let model_id = model_id_override
        .map(str::trim)
        .filter(|model| !model.is_empty())
        .map_or(resolved_model_id, str::to_string);
    cloud_wire_model_id(&model_id, bound_provider, None)
}

/// Try OpenRouter/OpenAI-compatible chat via env configuration.
/// Returns `None` when cloud env is not configured or request fails.
pub async fn try_cloud_chat_env(
    system_prompt: &str,
    user_message: &str,
    history: &[(String, String)],
    temperature: f64,
    max_tokens: u32,
    model_id_override: Option<&str>,
) -> Option<LlmResult> {
    let model_hint = model_id_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .or_else(|| std::env::var("CLOUD_MODEL_ID").ok())
        .or_else(|| std::env::var("DEFAULT_LLM_MODEL").ok())
        .unwrap_or_else(|| "openrouter/elephant-alpha".to_string());

    let cloud_hint = if is_cloud_model(&model_hint) {
        model_hint.clone()
    } else {
        std::env::var("DEFAULT_LLM_MODEL")
            .unwrap_or_else(|_| "openrouter/elephant-alpha".to_string())
    };

    let mut cfg = get_cloud_config(&cloud_hint).or_else(|| {
        if let Ok(api_key) = std::env::var("OPENROUTER_API_KEY") {
            if !api_key.trim().is_empty() {
                let model_id = model_hint.clone();
                return Some(CloudConfig {
                    base_url: crate::llm::client::openrouter_endpoint().ok()?,
                    api_key: api_key.trim().to_string(),
                    model_id,
                });
            }
        }
        if let (Ok(api_key), Ok(base_url)) = (
            std::env::var("OPENAI_API_KEY"),
            std::env::var("OPENAI_BASE_URL"),
        ) {
            if !api_key.trim().is_empty() && !base_url.trim().is_empty() {
                let model_id = model_hint.clone();
                return Some(CloudConfig {
                    base_url: base_url.trim_end_matches('/').to_string(),
                    api_key: api_key.trim().to_string(),
                    model_id,
                });
            }
        }
        None
    })?;

    let bound_provider = crate::company_os::model_gateway::active_host_model_binding()
        .map(|binding| binding.provider);
    cfg.model_id =
        env_cloud_chat_model_id(cfg.model_id, model_id_override, bound_provider.as_deref())?;

    let mut messages = vec![json!({"role": "system", "content": system_prompt})];
    for (user_msg, assistant_msg) in history {
        messages.push(json!({"role": "user", "content": user_msg}));
        messages.push(json!({"role": "assistant", "content": assistant_msg}));
    }
    messages.push(json!({"role": "user", "content": user_message}));

    let result = call_cloud_chat(&cfg, messages, temperature, max_tokens)
        .await
        .ok()?;
    if result.text.trim().is_empty() {
        return None;
    }
    Some(
        persist_provider_spend(
            &cfg.model_id,
            result,
            crate::company_os::model_gateway::active_company_id(),
        )
        .await,
    )
}

/// Result of an LLM call with metadata
#[derive(Clone, Debug)]
pub struct LlmResult {
    pub text: String,
    pub latency_ms: u64,
    pub tokens_generated: usize,
    /// Provider-reported usage. Local Ollama may only expose completion
    /// counts, so the fields remain optional and are preserved as null in the
    /// run receipt when unavailable.
    pub prompt_tokens: Option<usize>,
    pub completion_tokens: Option<usize>,
    pub total_tokens: Option<usize>,
    /// Provider-reported cost when available (for example OpenRouter). Local
    /// providers intentionally leave this unset rather than fabricating a
    /// price from an ambient model name.
    pub cost_usd: Option<f64>,
    pub cached: bool,
    pub timed_out: bool,
    /// True only when the provider returned its explicit terminal marker. A
    /// nonempty body without this marker is incomplete and must not advance a
    /// resumable Company OS cycle.
    pub provider_finished: bool,
    /// The provider's structured reasoning for `text` (OpenRouter
    /// `message.reasoning_details`), kept verbatim so the next call can replay
    /// it. `None` when the model returned none or the path cannot carry it.
    pub reasoning_details: Option<serde_json::Value>,
}

/// One completed exchange in a chat history. `reasoning_details` is the
/// provider's reasoning behind `assistant`; replaying it unmodified keeps a
/// reasoning model's plan across tool turns instead of rebuilding it.
#[derive(Clone, Debug, Default)]
pub struct ChatTurn {
    pub user: String,
    pub assistant: String,
    pub reasoning_details: Option<serde_json::Value>,
}

/// `HSM_WORKER_REASONING_PASSBACK=0|false|off` stops replaying reasoning.
/// Replay is the default: provider docs recommend it, and dropping it cost
/// reasoning models 12–40% on multi-tool agent benchmarks.
fn reasoning_passback_enabled() -> bool {
    !std::env::var("HSM_WORKER_REASONING_PASSBACK")
        .is_ok_and(|value| matches!(value.trim(), "0" | "false" | "off"))
}

/// OpenAI-compatible messages for a cloud chat call. Each earlier assistant
/// turn carries its `reasoning_details` exactly as the provider returned them
/// (OpenRouter requires the block sequence unmodified) when `replay_reasoning`.
fn cloud_chat_messages(
    system_prompt: &str,
    history: &[ChatTurn],
    user_message: &str,
    replay_reasoning: bool,
) -> Vec<serde_json::Value> {
    let mut messages = vec![json!({"role": "system", "content": system_prompt})];
    for turn in history {
        messages.push(json!({"role": "user", "content": turn.user}));
        let mut assistant = json!({"role": "assistant", "content": turn.assistant});
        if let Some(details) = turn.reasoning_details.as_ref().filter(|_| replay_reasoning) {
            assistant["reasoning_details"] = details.clone();
        }
        messages.push(assistant);
    }
    messages.push(json!({"role": "user", "content": user_message}));
    messages
}

async fn persist_provider_spend(
    model: &str,
    result: LlmResult,
    company_id_override: Option<Uuid>,
) -> LlmResult {
    if result.timed_out || result.text.trim_start().starts_with("[FALLBACK:") {
        publish_model_call_receipt(&result);
        return result;
    }
    if let Err(error) = crate::company_os::record_llm_spend(
        model,
        &result.text,
        result.tokens_generated,
        result.latency_ms,
        result.timed_out,
        result.cached,
        company_id_override,
    )
    .await
    {
        tracing::error!(
            target: "hsm_company_spend",
            %error,
            model,
            "provider result withheld because spend persistence failed"
        );
        let failed = LlmResult {
            text: format!("[FALLBACK: spend persistence failed: {error}]"),
            latency_ms: result.latency_ms,
            tokens_generated: 0,
            prompt_tokens: result.prompt_tokens,
            completion_tokens: result.completion_tokens,
            total_tokens: result.total_tokens,
            cost_usd: result.cost_usd,
            cached: false,
            timed_out: true,
            provider_finished: false,
            reasoning_details: None,
        };
        publish_model_call_receipt(&failed);
        return failed;
    }
    publish_model_call_receipt(&result);
    result
}

/// Publish a bounded model-call receipt only inside an authenticated host
/// binding scope. The native worker's live receipt monitor persists this event
/// next to tool receipts; callers outside a Company OS run get no ambient
/// model event and therefore cannot manufacture a run receipt.
fn publish_model_call_receipt(result: &LlmResult) {
    if crate::company_os::model_gateway::active_host_model_binding().is_none() {
        return;
    }
    let success = !result.timed_out && result.provider_finished && !result.text.is_empty();
    let mut event = crate::runtime_control::CompletionEvent::model_call(
        success,
        if success {
            "provider model call completed".into()
        } else {
            "provider model call failed".into()
        },
    );
    event.usage = Some(crate::company_os::runtime_event::RuntimeUsage {
        prompt_tokens: result.prompt_tokens.map(|value| value as i64),
        completion_tokens: result.completion_tokens.map(|value| value as i64),
        total_tokens: result.total_tokens.map(|value| value as i64),
    });
    event.cost_usd = result.cost_usd;
    crate::runtime_control::publish_completion(event);
}

/// Ollama client with latency budgeting
///
/// Uses Arc<Mutex<_>> wrapper to ensure Send + Sync for use across threads
pub struct OllamaClient {
    #[cfg(feature = "ollama-provider")]
    ollama: Arc<Mutex<Ollama>>,
    config: OllamaConfig,
    /// Latency history for adaptive budgeting
    latency_history: Arc<RwLock<Vec<u64>>>,
    /// Cumulative count of real LLM round-trips (excludes degraded fallbacks).
    usage_calls: Arc<AtomicU64>,
    /// Cumulative completion tokens across real LLM round-trips.
    usage_tokens: Arc<AtomicU64>,
    /// Cumulative provider-reported prompt tokens across calls that report them.
    usage_prompt_tokens: Arc<AtomicU64>,
    /// Calls without provider-reported prompt usage; makes aggregate completeness explicit.
    usage_prompt_unknown_calls: Arc<AtomicU64>,
}

/// Request for batching
struct BatchedRequest {
    prompt: String,
    response_tx: oneshot::Sender<LlmResult>,
}

use tokio::sync::oneshot;

impl OllamaClient {
    /// Create a new Ollama client
    pub fn new(config: OllamaConfig) -> Self {
        let mut config = config;
        let (host, port) = normalize_ollama_host_port(&config.host, config.port);
        config.host = host;
        config.port = port;

        #[cfg(feature = "ollama-provider")]
        let ollama = Ollama::new(&config.host, config.port);

        Self {
            #[cfg(feature = "ollama-provider")]
            ollama: Arc::new(Mutex::new(ollama)),
            config,
            latency_history: Arc::new(RwLock::new(Vec::new())),
            usage_calls: Arc::new(AtomicU64::new(0)),
            usage_tokens: Arc::new(AtomicU64::new(0)),
            usage_prompt_tokens: Arc::new(AtomicU64::new(0)),
            usage_prompt_unknown_calls: Arc::new(AtomicU64::new(0)),
        }
    }

    /// Get the current model name
    pub fn model(&self) -> &str {
        &self.config.model
    }

    /// The same client (sharing its daemon handle and usage counters) aimed
    /// at another model, for one stepped-down call.
    fn with_model(&self, model: String) -> Self {
        Self {
            #[cfg(feature = "ollama-provider")]
            ollama: self.ollama.clone(),
            config: OllamaConfig {
                model,
                ..self.config.clone()
            },
            latency_history: self.latency_history.clone(),
            usage_calls: self.usage_calls.clone(),
            usage_tokens: self.usage_tokens.clone(),
            usage_prompt_tokens: self.usage_prompt_tokens.clone(),
            usage_prompt_unknown_calls: self.usage_prompt_unknown_calls.clone(),
        }
    }

    /// Set the active model at runtime (used by `/model` control plane command).
    pub fn set_model(&mut self, model: impl Into<String>) {
        self.config.model = model.into();
    }

    /// Validate that this concrete native adapter can honor an immutable
    /// Company OS host binding.  The personal agent is an Ollama/OpenRouter
    /// adapter; it must not accept a binding for a vendor CLI or silently
    /// route a namespaced cloud model through local Ollama (or vice versa).
    pub fn validate_host_model_binding(
        &self,
        binding: &crate::company_os::host_model_binding::HostModelBinding,
    ) -> Result<(), String> {
        binding.validate_for_event()?;
        let provider = binding.provider.trim().to_ascii_lowercase();
        let model = binding.effective_model.trim();
        let foreign_namespace = CLOUD_VENDOR_NAMESPACES
            .iter()
            .any(|prefix| model.to_ascii_lowercase().starts_with(prefix));
        let lower_model = model.to_ascii_lowercase();
        let bare_cloud_like = lower_model.starts_with("gpt-")
            || lower_model.starts_with("o1")
            || lower_model.starts_with("o3")
            || lower_model.starts_with("claude-")
            || lower_model.starts_with("gemini-");

        match provider.as_str() {
            "ollama" | "local" => {
                if foreign_namespace || bare_cloud_like {
                    return Err(format!(
                        "provider {provider:?} cannot execute cloud-like model {model:?}"
                    ));
                }
            }
            "openrouter" => {
                // OpenRouter model ids are either explicitly namespaced or
                // carry a cloud/free marker.  A plain local tag here would
                // otherwise fall through to an ambient Ollama server.
                let cloud_named = model.to_ascii_lowercase().ends_with(":free")
                    || model.to_ascii_lowercase().contains(":cloud")
                    || model.to_ascii_lowercase().contains("-cloud");
                if !foreign_namespace && !cloud_named {
                    return Err(format!(
                        "provider openrouter requires a cloud/namespaced model, got {model:?}"
                    ));
                }
            }
            "omp" | "pi" | "subs" | "subscription" => {
                // These are Zeron-selected host lanes, not inference APIs.
                // A server-mediated child may preserve that immutable host
                // authority while executing an explicitly namespaced
                // OpenRouter model through this adapter.  Do not infer the
                // underlying provider from a bare/local model name.
                if binding.source != crate::company_os::host_model_binding::SOURCE_ZERON_SELECTED
                    || !lower_model.starts_with("openrouter/")
                {
                    return Err(format!(
                        "provider {provider:?} requires a Zeron-attested explicit OpenRouter model, got {model:?}"
                    ));
                }
            }
            other => {
                return Err(format!(
                    "native Ollama adapter cannot execute provider {other:?}; use its admitted host/vendor lane"
                ));
            }
        }
        Ok(())
    }

    fn active_host_model_error(&self) -> Option<String> {
        let binding = crate::company_os::model_gateway::active_host_model_binding()?;
        if let Err(error) = binding.validate_for_event() {
            return Some(format!("host model binding refused: {error}"));
        }
        if self.model() != binding.effective_model {
            return Some(format!(
                "host-bound model changed before inference (actual={:?}, bound={:?})",
                self.model(),
                binding.effective_model
            ));
        }
        self.validate_host_model_binding(&binding).err()
    }

    /// Ollama's Rust client types expose the provider response as serde values
    /// but their concrete structs have changed shape across minor releases.
    /// Read the wire-level `model` field without depending on a version-specific
    /// struct member, and fence a bound call when the daemon omits or changes
    /// that identity.
    #[cfg(feature = "ollama-provider")]
    fn validate_bound_ollama_observation<T: serde::Serialize>(response: &T) -> Result<(), String> {
        let Some(binding) = crate::company_os::model_gateway::active_host_model_binding() else {
            return Ok(());
        };
        let value = serde_json::to_value(response)
            .map_err(|error| format!("Ollama response could not be inspected: {error}"))?;
        // Fully qualified: this fn is behind `ollama-provider`, and a bare
        // `Value` resolves to nothing in scope here. Importing it at module
        // level would be an unused import in the default build, where this
        // whole function is compiled out.
        Self::validate_ollama_observed_model(
            &binding,
            value.get("model").and_then(serde_json::Value::as_str),
        )
    }

    /// Validate a provider-owned Ollama model observation against the immutable
    /// admission binding. Missing observations are refusals: treating the
    /// requested model as proof of execution would allow an Ollama daemon to
    /// substitute another installed tag without a durable contradiction.
    #[cfg(any(feature = "ollama-provider", test))]
    fn validate_ollama_observed_model(
        binding: &crate::company_os::host_model_binding::HostModelBinding,
        observed_model: Option<&str>,
    ) -> Result<(), String> {
        binding.validate_for_event()?;
        if binding.provider != "ollama" && binding.provider != "local" {
            return Err(format!(
                "native Ollama response contradicts bound provider {:?}",
                binding.provider
            ));
        }
        let observed = observed_model
            .map(str::trim)
            .filter(|model| !model.is_empty())
            .ok_or_else(|| "bound Ollama response did not report a model identity".to_string())?;
        if observed == ollama_wire_model_id(&binding.effective_model) {
            return Ok(());
        }
        binding.validate_observed_model(observed)
    }

    /// Generate text with latency budget enforcement.
    /// Routes as [`model_route`] reports: the cloud endpoint for OpenRouter ids
    /// (and Ollama cloud tags explicitly translated by `CLOUD_MODEL_ID`), the
    /// local Ollama daemon for everything else, Ollama-hosted `-cloud` tags included.
    pub async fn generate(&self, prompt: &str) -> LlmResult {
        if let Some(error) = self.active_host_model_error() {
            return self.fallback_result(&error);
        }
        #[cfg(feature = "ollama-provider")]
        let start = Instant::now();

        // Provider-namespaced models are cloud models, not Ollama tags. Route them
        // directly so a healthy local Ollama server cannot add a full timeout per turn.
        if let Some(cloud) = get_cloud_config(&self.config.model) {
            let messages = vec![json!({"role": "user", "content": prompt})];
            match call_cloud_chat(
                &cloud,
                messages,
                self.config.temperature,
                self.config.max_tokens,
            )
            .await
            {
                Ok(r) => {
                    self.record_call(r.latency_ms, r.prompt_tokens, r.tokens_generated)
                        .await;
                    return persist_provider_spend(
                        &cloud.model_id,
                        r,
                        crate::company_os::model_gateway::active_company_id(),
                    )
                    .await;
                }
                Err(e) => return self.fallback_result(&format!("Cloud generation failed: {e}")),
            }
        }

        #[cfg(feature = "ollama-provider")]
        {
            // Local Ollama daemon; it also serves Ollama-hosted cloud tags such as
            // qwen3-coder:480b-cloud after `ollama signin`.
            let request = GenerationRequest::new(
                ollama_wire_model_id(&self.config.model).to_string(),
                prompt.to_string(),
            )
            .options(
                ollama_rs::generation::options::GenerationOptions::default()
                    .temperature(self.config.temperature as f32)
                    .num_predict(self.config.max_tokens as i32),
            );

            let ollama = self.ollama.clone();

            match async move {
                let ollama = ollama.lock().await;
                ollama.generate(request).await
            }
            .await
            {
                Ok(response) => {
                    if let Err(error) = Self::validate_bound_ollama_observation(&response) {
                        return self.fallback_result(&error);
                    }
                    let latency = start.elapsed().as_millis() as u64;
                    self.record_call(
                        latency,
                        response.prompt_eval_count.map(|value| value as usize),
                        response.eval_count.unwrap_or(0) as usize,
                    )
                    .await;
                    let result = LlmResult {
                        text: response.response,
                        latency_ms: latency,
                        tokens_generated: response.eval_count.unwrap_or(0) as usize,
                        prompt_tokens: response.prompt_eval_count.map(|value| value as usize),
                        completion_tokens: response.eval_count.map(|value| value as usize),
                        total_tokens: response.eval_count.map(|value| value as usize),
                        cost_usd: None,
                        cached: false,
                        timed_out: false,
                        // Mirror chat()'s reliance on the provider's own
                        // terminal marker rather than assuming success: only
                        // `done == true` means Ollama reported this response
                        // as complete, not truncated.
                        provider_finished: response.done,
                        reasoning_details: None,
                    };
                    persist_provider_spend(
                        &self.config.model,
                        result,
                        crate::company_os::model_gateway::active_company_id(),
                    )
                    .await
                }
                Err(e) => {
                    let err_msg = e.to_string();
                    eprintln!("Ollama error: {}", err_msg);
                    // Fall back to cloud API if model is cloud-named and configured
                    if let Some(cloud) = get_cloud_config(&self.config.model) {
                        let messages = vec![json!({"role": "user", "content": prompt})];
                        if let Ok(r) = call_cloud_chat(
                            &cloud,
                            messages,
                            self.config.temperature,
                            self.config.max_tokens,
                        )
                        .await
                        {
                            self.record_call(r.latency_ms, r.prompt_tokens, r.tokens_generated)
                                .await;
                            return persist_provider_spend(
                                &cloud.model_id,
                                r,
                                crate::company_os::model_gateway::active_company_id(),
                            )
                            .await;
                        }
                    }
                    self.fallback_result(&err_msg)
                }
            }
        }

        #[cfg(not(feature = "ollama-provider"))]
        self.fallback_result("Local Ollama support is not compiled; enable ollama-provider")
    }

    /// Chat with proper system/user message roles (uses /api/chat endpoint).
    /// Routes as [`model_route`] reports: the cloud endpoint for OpenRouter ids
    /// (and Ollama cloud tags explicitly translated by `CLOUD_MODEL_ID`), the
    /// local Ollama daemon for everything else, Ollama-hosted `-cloud` tags included.
    pub async fn chat(
        &self,
        system_prompt: &str,
        user_message: &str,
        history: &[(String, String)],
    ) -> LlmResult {
        let turns = history
            .iter()
            .map(|(user, assistant)| ChatTurn {
                user: user.clone(),
                assistant: assistant.clone(),
                reasoning_details: None,
            })
            .collect::<Vec<_>>();
        self.chat_turns(system_prompt, user_message, &turns).await
    }

    /// [`Self::chat`] with each earlier turn's provider reasoning, replayed on
    /// cloud calls (see [`reasoning_passback_enabled`]).
    pub async fn chat_turns(
        &self,
        system_prompt: &str,
        user_message: &str,
        history: &[ChatTurn],
    ) -> LlmResult {
        if let Some(error) = self.active_host_model_error() {
            return self.fallback_result(&error);
        }
        // A paid call that would cross a spend ceiling may step down the
        // configured ladder. The cheaper turn runs under its own derived
        // binding and is re-checked at capacity acquisition; it is not
        // re-planned.
        if get_cloud_config(&self.config.model).is_some() {
            let counter = crate::llm::token_counting::counter_for_model(&self.config.model);
            let usage = crate::company_os::model_gateway::ProjectedUsage::new(
                hsm_agent_context::TokenCounter::count_bytes(
                    &*counter,
                    chat_prompt_bytes(system_prompt, user_message, history),
                ) as u64,
                Some(u64::from(self.config.max_tokens)),
            );
            match crate::company_os::model_gateway::plan_active_spend_step_down(
                &self.config.model,
                usage,
            )
            .await
            {
                Ok(Some(step)) => {
                    let degraded = self.with_model(step.model);
                    let turn = degraded.dispatch_chat_turns(system_prompt, user_message, history);
                    return match step.binding {
                        Some(binding) => {
                            crate::company_os::model_gateway::with_host_model_binding(binding, turn)
                                .await
                        }
                        None => turn.await,
                    };
                }
                Ok(None) => {}
                Err(error) => {
                    return self.fallback_result(&format!("spend step-down check failed: {error}"))
                }
            }
        }
        self.dispatch_chat_turns(system_prompt, user_message, history)
            .await
    }

    /// [`Self::chat_turns`] after spend planning, on this client's model.
    async fn dispatch_chat_turns(
        &self,
        system_prompt: &str,
        user_message: &str,
        history: &[ChatTurn],
    ) -> LlmResult {
        if let Some(error) = self.active_host_model_error() {
            return self.fallback_result(&error);
        }
        tracing::info!(
            target: "hsm.harness.llm.chat",
            llm_model_hint = %self.config.model,
            history_pairs = history.len(),
            "llm chat"
        );
        #[cfg(feature = "ollama-provider")]
        let start = Instant::now();

        // Provider-namespaced models are cloud models, not Ollama tags.
        if let Some(cloud) = get_cloud_config(&self.config.model) {
            let api_messages = cloud_chat_messages(
                system_prompt,
                history,
                user_message,
                reasoning_passback_enabled(),
            );
            match call_cloud_chat(
                &cloud,
                api_messages,
                self.config.temperature,
                self.config.max_tokens,
            )
            .await
            {
                Ok(r) => {
                    self.record_call(r.latency_ms, r.prompt_tokens, r.tokens_generated)
                        .await;
                    // Cloud routes only: local Ollama reports just the prompt
                    // tokens it did not serve from its KV cache.
                    if let Some(prompt_tokens) = r.prompt_tokens {
                        crate::llm::token_counting::observe_prompt_usage(
                            &self.config.model,
                            chat_prompt_bytes(system_prompt, user_message, history),
                            prompt_tokens as u64,
                        );
                    }
                    return persist_provider_spend(
                        &cloud.model_id,
                        r,
                        crate::company_os::model_gateway::active_company_id(),
                    )
                    .await;
                }
                Err(e) => return self.fallback_result(&format!("Cloud chat failed: {e}")),
            }
        }

        #[cfg(feature = "ollama-provider")]
        {
            // Local Ollama daemon; it also serves Ollama-hosted cloud tags such as
            // qwen3-coder:480b-cloud after `ollama signin`.
            let mut messages = vec![ChatMessage::new(
                MessageRole::System,
                system_prompt.to_string(),
            )];

            for turn in history {
                messages.push(ChatMessage::new(MessageRole::User, turn.user.clone()));
                messages.push(ChatMessage::new(
                    MessageRole::Assistant,
                    turn.assistant.clone(),
                ));
            }

            messages.push(ChatMessage::new(
                MessageRole::User,
                user_message.to_string(),
            ));

            // Mirror generate(): enforce a generation-length cap on the chat path too.
            // Without num_predict, a weak local model emits degenerate, very long
            // outputs as the accumulated-context prompt grows — the e4/e5 cost blowup
            // (≈9 calls but 42k tokens / 110s). num_predict bounds completion to
            // max_tokens, the same cap generate() already applies.
            let request = ChatMessageRequest::new(
                ollama_wire_model_id(&self.config.model).to_string(),
                messages,
            )
            .options(
                ollama_rs::generation::options::GenerationOptions::default()
                    .temperature(self.config.temperature as f32)
                    .num_predict(self.config.max_tokens as i32),
            );

            let ollama = self.ollama.clone();
            let budget = Duration::from_millis(self.config.latency_budget_ms.max(5_000));

            let result = match timeout(budget, async move {
                let ollama = ollama.lock().await;
                ollama.send_chat_messages(request).await
            })
            .await
            {
                Ok(Ok(response)) => {
                    if let Err(error) = Self::validate_bound_ollama_observation(&response) {
                        return self.fallback_result(&error);
                    }
                    let latency = start.elapsed().as_millis() as u64;
                    let provider_finished = response.final_data.is_some();
                    self.record_call(
                        latency,
                        response
                            .final_data
                            .as_ref()
                            .map(|d| usize::from(d.prompt_eval_count)),
                        response
                            .final_data
                            .as_ref()
                            .map(|d| d.eval_count as usize)
                            .unwrap_or(0),
                    )
                    .await;

                    let result = LlmResult {
                        text: response.message.content,
                        latency_ms: latency,
                        tokens_generated: response
                            .final_data
                            .as_ref()
                            .map(|d| d.eval_count as usize)
                            .unwrap_or(0),
                        prompt_tokens: response
                            .final_data
                            .as_ref()
                            .map(|d| usize::from(d.prompt_eval_count)),
                        completion_tokens: response
                            .final_data
                            .as_ref()
                            .map(|d| d.eval_count as usize),
                        total_tokens: response.final_data.as_ref().map(|d| d.eval_count as usize),
                        cost_usd: None,
                        cached: false,
                        timed_out: false,
                        provider_finished,
                        reasoning_details: None,
                    };
                    persist_provider_spend(
                        &self.config.model,
                        result,
                        crate::company_os::model_gateway::active_company_id(),
                    )
                    .await
                }
                Ok(Err(e)) => {
                    let err_msg = e.to_string();
                    eprintln!("Ollama chat error: {}", err_msg);
                    // Fall back to cloud API if model is cloud-named and configured
                    if let Some(cloud) = get_cloud_config(&self.config.model) {
                        let api_messages = cloud_chat_messages(
                            system_prompt,
                            history,
                            user_message,
                            reasoning_passback_enabled(),
                        );
                        if let Ok(r) = call_cloud_chat(
                            &cloud,
                            api_messages,
                            self.config.temperature,
                            self.config.max_tokens,
                        )
                        .await
                        {
                            self.record_call(r.latency_ms, r.prompt_tokens, r.tokens_generated)
                                .await;
                            return persist_provider_spend(
                                &cloud.model_id,
                                r,
                                crate::company_os::model_gateway::active_company_id(),
                            )
                            .await;
                        }
                    }
                    self.fallback_result(&err_msg)
                }
                Err(_) => {
                    let secs = self.config.latency_budget_ms / 1000;
                    eprintln!(
                        "Ollama chat timed out after {}s (OLLAMA_LATENCY_BUDGET_MS)",
                        secs
                    );
                    self.fallback_result(&format!(
                        "Ollama chat timed out after {secs}s (OLLAMA_LATENCY_BUDGET_MS)"
                    ))
                }
            };

            result
        }

        #[cfg(not(feature = "ollama-provider"))]
        self.fallback_result("Local Ollama support is not compiled; enable ollama-provider")
    }

    /// Generate with fallback on timeout
    pub async fn generate_with_fallback(
        &self,
        prompt: &str,
        fallback_fn: impl FnOnce() -> String,
    ) -> LlmResult {
        let result = self.generate(prompt).await;

        if result.timed_out || result.text.is_empty() {
            LlmResult {
                text: fallback_fn(),
                latency_ms: result.latency_ms,
                tokens_generated: 0,
                prompt_tokens: result.prompt_tokens,
                completion_tokens: result.completion_tokens,
                total_tokens: result.total_tokens,
                cost_usd: result.cost_usd,
                cached: false,
                timed_out: true,
                provider_finished: false,
                reasoning_details: None,
            }
        } else {
            result
        }
    }

    /// Check if Ollama server is available
    pub async fn check_available(&self) -> bool {
        self.is_available().await
    }

    /// Check if Ollama server or cloud API is available
    pub async fn is_available(&self) -> bool {
        if self.active_host_model_error().is_some() {
            return false;
        }
        // Cloud model with config: assume available (no local Ollama needed)
        if is_cloud_model(&self.config.model) && get_cloud_config(&self.config.model).is_some() {
            return true;
        }
        #[cfg(feature = "ollama-provider")]
        {
            let ollama = self.ollama.clone();
            matches!(
                timeout(Duration::from_secs(2), async move {
                    let ollama = ollama.lock().await;
                    ollama.list_local_models().await
                })
                .await,
                Ok(Ok(_))
            )
        }

        #[cfg(not(feature = "ollama-provider"))]
        false
    }

    /// Get average latency from history
    pub async fn average_latency(&self) -> f64 {
        let history = self.latency_history.read().await;
        if history.is_empty() {
            0.0
        } else {
            history.iter().sum::<u64>() as f64 / history.len() as f64
        }
    }

    /// Adjust latency budget based on observed latencies
    pub async fn adjust_budget(&mut self, percentile: f64) {
        let history = self.latency_history.read().await;
        if history.len() < 10 {
            return;
        }

        let mut sorted = history.clone();
        sorted.sort_unstable();

        let idx = ((percentile / 100.0) * sorted.len() as f64) as usize;
        let new_budget = sorted[idx.min(sorted.len() - 1)];

        // Add 20% headroom
        self.config.latency_budget_ms = (new_budget as f64 * 1.2) as u64;
    }

    /// Record one real LLM round-trip and provider-reported usage.
    /// Called exactly once per successful call (never on degraded fallbacks).
    async fn record_call(&self, latency: u64, prompt_tokens: Option<usize>, tokens: usize) {
        self.usage_calls.fetch_add(1, Ordering::Relaxed);
        self.usage_tokens
            .fetch_add(tokens as u64, Ordering::Relaxed);
        if let Some(prompt_tokens) = prompt_tokens {
            self.usage_prompt_tokens
                .fetch_add(prompt_tokens as u64, Ordering::Relaxed);
        } else {
            self.usage_prompt_unknown_calls
                .fetch_add(1, Ordering::Relaxed);
        }
        let mut history = self.latency_history.write().await;
        history.push(latency);
        // Keep last 100 measurements
        if history.len() > 100 {
            history.remove(0);
        }
    }

    /// Cumulative (real LLM calls, completion tokens) since construction.
    /// Diff snapshots across an epoch to attribute cost.
    pub fn usage_snapshot(&self) -> (u64, u64) {
        (
            self.usage_calls.load(Ordering::Relaxed),
            self.usage_tokens.load(Ordering::Relaxed),
        )
    }

    /// Detailed cumulative usage since construction. Prompt-token totals are
    /// marked incomplete if any successful provider call omitted that metric.
    pub fn detailed_usage_snapshot(&self) -> OllamaUsageSnapshot {
        OllamaUsageSnapshot {
            calls: self.usage_calls.load(Ordering::Relaxed),
            completion_tokens: self.usage_tokens.load(Ordering::Relaxed),
            prompt_tokens: self.usage_prompt_tokens.load(Ordering::Relaxed),
            prompt_unknown_calls: self.usage_prompt_unknown_calls.load(Ordering::Relaxed),
        }
    }

    fn fallback_result(&self, message: &str) -> LlmResult {
        // A bound Company OS run must fail closed. Returning a synthetic
        // `[FALLBACK: …]` assistant message would look like a provider answer
        // to a harness that only checks `text`; the immutable receipt would
        // then claim work that no provider completed. Keep the diagnostic in
        // logs/telemetry and expose an empty, timed-out result to the caller.
        let text = if crate::company_os::model_gateway::active_host_model_binding().is_some() {
            tracing::warn!(target: "hsm.harness.llm", %message, "bound Ollama call failed closed");
            String::new()
        } else {
            format!("[FALLBACK: {}]", message)
        };
        LlmResult {
            text,
            latency_ms: 0,
            tokens_generated: 0,
            prompt_tokens: None,
            completion_tokens: None,
            total_tokens: None,
            cost_usd: None,
            cached: false,
            timed_out: true,
            provider_finished: false,
            reasoning_details: None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OllamaUsageSnapshot {
    pub calls: u64,
    pub completion_tokens: u64,
    pub prompt_tokens: u64,
    pub prompt_unknown_calls: u64,
}

fn host_bound_reported_model_matches(
    binding: &crate::company_os::host_model_binding::HostModelBinding,
    reported: &str,
) -> bool {
    if reported == binding.effective_model {
        return true;
    }
    let openrouter_host_lane = binding.provider.eq_ignore_ascii_case("openrouter")
        || (binding.source == crate::company_os::host_model_binding::SOURCE_ZERON_SELECTED
            && matches!(
                binding.provider.trim().to_ascii_lowercase().as_str(),
                "omp" | "pi" | "subs" | "subscription"
            ));
    openrouter_host_lane
        && binding
            .effective_model
            .strip_prefix("openrouter/")
            .is_some_and(|model| model == reported)
}

/// Batched Ollama client for efficient request processing
pub struct BatchedOllamaClient {
    inner: Arc<OllamaClient>,
    config: OllamaConfig,
    /// Request queue for batching
    request_queue: Arc<Mutex<Vec<BatchedRequest>>>,
    /// Background batch processing task
    _batch_task: tokio::task::JoinHandle<()>,
}

impl BatchedOllamaClient {
    /// Create a new batched client with background processing
    pub async fn new(config: OllamaConfig) -> Self {
        let inner = Arc::new(OllamaClient::new(config.clone()));
        let request_queue = Arc::new(Mutex::new(Vec::new()));

        // Start background batch processor
        let queue_clone = request_queue.clone();
        let inner_clone = inner.clone();
        let batch_size = config.batch_size;
        let batch_timeout = Duration::from_millis(config.batch_timeout_ms);

        let _batch_task = tokio::spawn(async move {
            let mut interval = tokio::time::interval(batch_timeout);

            loop {
                interval.tick().await;

                let batch: Vec<BatchedRequest> = {
                    let mut queue = queue_clone.lock().await;
                    if queue.len() >= batch_size {
                        queue.drain(..batch_size).collect()
                    } else if !queue.is_empty() {
                        // Process partial batch on timeout
                        queue.drain(..).collect()
                    } else {
                        continue;
                    }
                };

                // Process batch concurrently
                for request in batch {
                    let inner = inner_clone.clone();
                    tokio::spawn(async move {
                        let result = inner.generate(&request.prompt).await;
                        let _ = request.response_tx.send(result);
                    });
                }
            }
        });

        Self {
            inner,
            config,
            request_queue,
            _batch_task,
        }
    }

    /// Submit a request to the batch queue
    pub async fn generate(&self, prompt: &str) -> LlmResult {
        if !self.config.enable_batching {
            // Direct call if batching disabled
            return self.inner.generate(prompt).await;
        }

        let (tx, rx) = oneshot::channel();
        let request = BatchedRequest {
            prompt: prompt.to_string(),
            response_tx: tx,
        };

        {
            let mut queue = self.request_queue.lock().await;
            queue.push(request);
        }

        // Wait for response with timeout
        match timeout(Duration::from_millis(self.config.latency_budget_ms * 2), rx).await {
            Ok(Ok(result)) => result,
            _ => self.inner.fallback_result("Batch processing timeout"),
        }
    }

    /// Check if underlying client is available
    pub async fn is_available(&self) -> bool {
        self.inner.is_available().await
    }
}

/// Simple council decision prompt builder
pub struct CouncilPromptBuilder;

impl CouncilPromptBuilder {
    /// Build prompt for council mode selection
    pub fn mode_selection_prompt(complexity: f64, urgency: f64, proposal_title: &str) -> String {
        format!(
            "You are a council routing system. Given a proposal with:\n\
             - Complexity: {:.2} (0=simple, 1=complex)\n\
             - Urgency: {:.2} (0=low, 1=high)\n\
             - Title: {}\n\n\
             Select the best council mode:\n\
             - Simple: For routine, low-complexity proposals (fast, efficient)\n\
             - Orchestrate: For urgent proposals requiring coordination\n\
             - LLM: For complex proposals requiring deep reasoning\n\n\
             Respond with ONLY one word: Simple, Orchestrate, or LLM",
            complexity, urgency, proposal_title
        )
    }

    /// Build prompt for council decision
    pub fn decision_prompt(
        mode: &str,
        complexity: f64,
        urgency: f64,
        proposal_title: &str,
        proposal_desc: &str,
    ) -> String {
        format!(
            "You are a council member in {} mode.\n\n\
             PROPOSAL: {}\n\
             Description: {}\n\
             Complexity: {:.2}\n\
             Urgency: {:.2}\n\n\
             Based on the mode's strengths and the proposal characteristics,\n\
             make a decision: Approve, Reject, or Defer\n\n\
             Respond with ONLY one word: Approve, Reject, or Defer",
            mode, proposal_title, proposal_desc, complexity, urgency
        )
    }

    /// Parse mode from LLM response
    pub fn parse_mode(response: &str) -> &str {
        let normalized = response.trim().to_lowercase();
        if normalized.contains("orchestrate") {
            "Orchestrate"
        } else if normalized.contains("llm") || normalized.contains("complex") {
            "LLM"
        } else {
            "Simple"
        }
    }

    /// Parse decision from LLM response
    pub fn parse_decision(response: &str) -> &str {
        let normalized = response.trim().to_lowercase();
        if normalized.contains("approve") {
            "Approve"
        } else if normalized.contains("reject") {
            "Reject"
        } else {
            "Defer"
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cloud_messages_replay_each_turns_reasoning_verbatim() {
        let details = json!([
            {"type": "reasoning.text", "text": "check the ledger first", "format": "unknown", "index": 0}
        ]);
        let history = [
            ChatTurn {
                user: "task".into(),
                assistant: r#"{"tool": "company_list_tasks", "parameters": {}}"#.into(),
                reasoning_details: Some(details.clone()),
            },
            ChatTurn {
                user: "Tool 'company_list_tasks' returned: []".into(),
                assistant: "no reasoning on this turn".into(),
                reasoning_details: None,
            },
        ];

        let messages = cloud_chat_messages("system", &history, "continue", true);

        assert_eq!(messages.len(), 6, "system + 2 turns + latest user message");
        assert_eq!(
            messages[2],
            json!({
                "role": "assistant",
                "content": r#"{"tool": "company_list_tasks", "parameters": {}}"#,
                "reasoning_details": details,
            }),
            "reasoning is replayed unmodified on the turn it came from"
        );
        assert!(messages[4].get("reasoning_details").is_none());
        assert_eq!(messages[5], json!({"role": "user", "content": "continue"}));

        let without = cloud_chat_messages("system", &history, "continue", false);
        assert!(
            without
                .iter()
                .all(|message| message.get("reasoning_details").is_none()),
            "HSM_WORKER_REASONING_PASSBACK=0 sends no reasoning"
        );
    }

    /// OpenRouter `:free` ids must route to the cloud path, never to local
    /// Ollama — while registry-namespaced local tags stay local even though
    /// they contain a `/`.
    #[test]
    fn openrouter_free_ids_are_cloud_and_local_namespaced_tags_are_not() {
        for cloud in [
            "nvidia/nemotron-3-super-120b-a12b:free",
            "qwen/qwen3-235b:free",
            "deepseek/deepseek-chat",
            "x-ai/grok-4",
            "openrouter/elephant-alpha",
        ] {
            assert!(is_cloud_model(cloud), "{cloud} must be cloud-routed");
        }
        for local in [
            "qwen2.5:1.5b",
            "qwen3-embedding:0.6b",
            "dengcao/Qwen3-Reranker-0.6B:Q8_0",
            "frob/unlimited-ocr:Q8_0",
        ] {
            assert!(!is_cloud_model(local), "{local} must stay local");
        }
    }

    /// Moonshot publishes on OpenRouter as `moonshotai/…`; without that
    /// namespace `/model kimi` fell through to a local Ollama that cannot
    /// serve it.
    #[test]
    fn moonshotai_ids_are_cloud_routed() {
        assert!(is_cloud_model("moonshotai/kimi-k3"));
    }

    /// A cloud-only id with no credential must surface as unavailable instead
    /// of silently falling through to local Ollama; Ollama-hosted `-cloud`
    /// tags and plain local tags still belong to the Ollama daemon.
    #[test]
    fn cloud_only_ids_without_a_route_are_reported_unavailable() {
        for cloud_only in [
            "anthropic/claude-sonnet-5",
            "openai/gpt-4",
            "moonshotai/kimi-k3",
            "qwen/qwen3-235b:free",
        ] {
            assert_eq!(
                classify_model_route(cloud_only, None),
                ModelRoute::CloudUnavailable,
                "{cloud_only} has no cloud credential"
            );
        }
        for local in [
            "qwen3-coder:480b-cloud",
            "llama3.2",
            "dengcao/Qwen3-Reranker-0.6B:Q8_0",
        ] {
            assert_eq!(
                classify_model_route(local, None),
                ModelRoute::Ollama,
                "{local} is served by the Ollama daemon"
            );
        }
        assert_eq!(
            classify_model_route("openai/gpt-4", Some("openai/gpt-4".to_string())),
            ModelRoute::Cloud {
                wire_model_id: "openai/gpt-4".to_string()
            }
        );
    }

    /// Regression: with OPENROUTER_API_KEY set, the TUI default
    /// `qwen3-coder:480b-cloud` was sent to OpenRouter verbatim. OpenRouter has
    /// no such id, and chat() returned that error without trying the local
    /// Ollama daemon that serves the tag.
    #[test]
    fn ollama_cloud_tags_are_not_sent_to_openrouter_verbatim() {
        for tag in ["qwen3-coder:480b-cloud", "kimi-k2.6:cloud"] {
            assert_eq!(
                cloud_wire_model_id(tag, None, None),
                None,
                "{tag} belongs to the Ollama daemon"
            );
            assert_eq!(
                cloud_wire_model_id(tag, None, Some(tag.to_string())),
                None,
                "CLOUD_MODEL_ID={tag} translates nothing"
            );
            assert_eq!(
                cloud_wire_model_id(tag, Some("ollama"), None),
                None,
                "an ollama binding keeps {tag} on the daemon"
            );
        }
        assert_eq!(
            classify_model_route(
                "qwen3-coder:480b-cloud",
                cloud_wire_model_id("qwen3-coder:480b-cloud", None, None)
            ),
            ModelRoute::Ollama
        );

        // Explicit mappings still reach the cloud route.
        assert_eq!(
            cloud_wire_model_id(
                "qwen3-coder:480b-cloud",
                None,
                Some("qwen/qwen3-coder".to_string())
            ),
            Some("qwen/qwen3-coder".to_string()),
            "CLOUD_MODEL_ID is an explicit translation"
        );
        assert_eq!(
            cloud_wire_model_id(
                "qwen3-coder:480b-cloud",
                Some("openrouter"),
                Some("qwen/qwen3-coder".to_string())
            ),
            Some("qwen3-coder:480b-cloud".to_string()),
            "an openrouter binding owns the id; CLOUD_MODEL_ID does not apply"
        );
        assert_eq!(
            cloud_wire_model_id("openrouter/x-ai/grok-4", None, None),
            Some("x-ai/grok-4".to_string())
        );
    }

    /// Regression: a company-adopted `-cloud` tag was bound with provider
    /// `openrouter`, and that provider sends the tag to OpenRouter verbatim.
    /// The adopted binding keeps it on the Ollama daemon, whose reported model
    /// is then checked against the binding like any local tag.
    #[test]
    fn company_adopted_ollama_cloud_tag_routes_to_the_ollama_daemon() {
        let tag = "qwen3-coder:480b-cloud";
        let binding =
            crate::company_os::host_model_binding::HostModelBinding::company_adopted_fallback(tag)
                .unwrap();
        OllamaClient::new(OllamaConfig {
            model: tag.into(),
            ..OllamaConfig::default()
        })
        .validate_host_model_binding(&binding)
        .expect("the native adapter accepts the adopted tag");
        assert_eq!(
            classify_model_route(
                tag,
                cloud_wire_model_id(tag, Some(binding.provider.as_str()), None)
            ),
            ModelRoute::Ollama,
            "bound provider {:?} must keep {tag} on the daemon",
            binding.provider
        );
        OllamaClient::validate_ollama_observed_model(&binding, Some(tag))
            .expect("the daemon's reported model satisfies the binding");
    }

    /// Regression: `try_cloud_chat_env` (Ralph's OpenRouter-first path) sent an
    /// Ollama cloud tag from `CLOUD_MODEL_ID`, `DEFAULT_LLM_MODEL`, or
    /// `RALPH_OPENROUTER_MODEL` to OpenRouter verbatim. Declining lets the
    /// caller fall back to the Ollama daemon.
    #[test]
    fn env_cloud_chat_declines_ollama_cloud_tags() {
        let tag = "qwen3-coder:480b-cloud";
        assert_eq!(
            env_cloud_chat_model_id(tag.into(), None, None),
            None,
            "a tag resolved from the environment"
        );
        assert_eq!(
            env_cloud_chat_model_id("openrouter/elephant-alpha".into(), Some(tag), None),
            None,
            "a tag passed as RALPH_OPENROUTER_MODEL"
        );
        assert_eq!(
            env_cloud_chat_model_id(tag.into(), Some("qwen/qwen3-coder"), None),
            Some("qwen/qwen3-coder".to_string()),
            "an explicit OpenRouter override still wins"
        );
        assert_eq!(
            env_cloud_chat_model_id("openai/gpt-oss-120b:free".into(), Some("  "), None),
            Some("openai/gpt-oss-120b:free".to_string()),
            "a blank override keeps the resolved id"
        );
    }

    /// A Company-adopted vendor model namespaces the provider, but OpenRouter
    /// 400s on `openrouter/<vendor>/<model>`. Its own meta-models are real ids
    /// and must survive unchanged, so the strip is conditional on the
    /// remainder still being vendor-namespaced.
    #[test]
    fn openrouter_wire_ids_strip_only_the_provider_namespace() {
        assert_eq!(
            openrouter_wire_model_id("openrouter/minimax/minimax-m3:free"),
            "minimax/minimax-m3:free"
        );
        assert_eq!(
            openrouter_wire_model_id("openrouter/x-ai/grok-4"),
            "x-ai/grok-4"
        );
        for unchanged in [
            "openrouter/free",
            "openrouter/auto",
            "openrouter/elephant-alpha",
            "minimax/minimax-m3:free",
            "qwen2.5:1.5b",
        ] {
            assert_eq!(
                openrouter_wire_model_id(unchanged),
                unchanged,
                "{unchanged} must reach the provider unchanged"
            );
        }
    }

    #[test]
    fn native_host_binding_rejects_provider_model_contradictions() {
        let client = OllamaClient::new(OllamaConfig {
            model: "qwen2.5:1.5b".into(),
            ..OllamaConfig::default()
        });
        let local =
            crate::company_os::host_model_binding::HostModelBinding::company_adopted_fallback(
                "qwen2.5:1.5b",
            )
            .unwrap();
        client
            .validate_host_model_binding(&local)
            .expect("ollama fallback should use the local adapter");

        let cloud =
            crate::company_os::host_model_binding::HostModelBinding::company_adopted_fallback(
                "openrouter/qwen3-coder",
            )
            .unwrap();
        client
            .validate_host_model_binding(&cloud)
            .expect("namespaced fallback should use the OpenRouter adapter");

        let mut cloud_as_local = cloud.clone();
        cloud_as_local.provider = "ollama".into();
        assert!(client
            .validate_host_model_binding(&cloud_as_local)
            .expect_err("a cloud namespace must not fall through to Ollama")
            .contains("cannot execute cloud-like model"));

        let mut local_as_cloud = local.clone();
        local_as_cloud.provider = "openrouter".into();
        assert!(client
            .validate_host_model_binding(&local_as_cloud)
            .expect_err("a local tag must not be sent to OpenRouter")
            .contains("requires a cloud/namespaced model"));

        let bare_cloud =
            crate::company_os::host_model_binding::HostModelBinding::company_adopted_fallback(
                "gpt-4o-mini",
            )
            .unwrap();
        assert_eq!(bare_cloud.provider, "openrouter");
        assert!(client
            .validate_host_model_binding(&bare_cloud)
            .expect_err("bare cloud ids must not fall through to local Ollama")
            .contains("requires a cloud/namespaced model"));

        let vendor = crate::company_os::host_model_binding::HostModelBinding::host_selected(
            crate::company_os::host_model_binding::SOURCE_ZERON_SELECTED,
            "claude",
            "claude-opus-5",
            "zeron-run:test",
        )
        .unwrap();
        assert!(client
            .validate_host_model_binding(&vendor)
            .expect_err("vendor host lanes must not be routed through Ollama")
            .contains("cannot execute provider"));
    }

    #[test]
    fn native_cloud_adapter_accepts_only_explicit_openrouter_models_from_zeron_omp() {
        let client = OllamaClient::new(OllamaConfig {
            model: "openrouter/stealth/ox-alpha".into(),
            ..OllamaConfig::default()
        });
        let binding = crate::company_os::host_model_binding::HostModelBinding::host_selected(
            crate::company_os::host_model_binding::SOURCE_ZERON_SELECTED,
            "omp",
            "openrouter/stealth/ox-alpha",
            "zeron-desktop:parent-run",
        )
        .unwrap();

        client
            .validate_host_model_binding(&binding)
            .expect("Zeron-attested OMP may preserve authority for an explicit OpenRouter model");
        assert!(host_bound_reported_model_matches(
            &binding,
            "stealth/ox-alpha"
        ));
        assert!(!host_bound_reported_model_matches(
            &binding,
            "stealth/other"
        ));

        let mut ambiguous = binding;
        ambiguous.model = "qwen2.5:1.5b".into();
        ambiguous.requested_model = Some("qwen2.5:1.5b".into());
        ambiguous.effective_model = "qwen2.5:1.5b".into();
        assert!(client
            .validate_host_model_binding(&ambiguous)
            .expect_err("OMP must not imply a provider for a local or bare model")
            .contains("requires a Zeron-attested explicit OpenRouter model"));
    }

    #[test]
    fn a_prefixed_local_model_is_sent_and_matched_under_its_daemon_name() {
        assert_eq!(ollama_wire_model_id("ollama/qwen3:8b"), "qwen3:8b");
        assert_eq!(ollama_wire_model_id("qwen3:8b"), "qwen3:8b");
        assert_eq!(ollama_wire_model_id("hf.co/acme/m:q4"), "hf.co/acme/m:q4");
        let binding =
            crate::company_os::host_model_binding::HostModelBinding::company_adopted_fallback(
                "ollama/qwen3:8b",
            )
            .unwrap();
        OllamaClient::validate_ollama_observed_model(&binding, Some("qwen3:8b"))
            .expect("the daemon reports the tag without the prefix");
        OllamaClient::validate_ollama_observed_model(&binding, Some("qwen3:4b"))
            .expect_err("another installed tag still contradicts the binding");
    }

    #[test]
    fn an_out_of_range_latency_budget_is_clamped_not_reset() {
        assert_eq!(latency_budget_ms(Some("2000000"), 60_000), 900_000);
        assert_eq!(latency_budget_ms(Some("1"), 60_000), 5_000);
        assert_eq!(latency_budget_ms(Some("120000"), 60_000), 120_000);
        assert_eq!(latency_budget_ms(Some("soon"), 60_000), 60_000);
        assert_eq!(latency_budget_ms(None, 60_000), 60_000);
    }

    #[test]
    fn bound_ollama_observation_requires_exact_provider_model_identity() {
        let binding =
            crate::company_os::host_model_binding::HostModelBinding::company_adopted_fallback(
                "qwen2.5:1.5b",
            )
            .unwrap();
        assert!(
            OllamaClient::validate_ollama_observed_model(&binding, Some("qwen2.5:1.5b")).is_ok()
        );
        assert!(OllamaClient::validate_ollama_observed_model(&binding, None)
            .expect_err("missing provider identity must fail closed")
            .contains("did not report a model identity"));
        assert!(
            OllamaClient::validate_ollama_observed_model(&binding, Some("qwen3:8b"))
                .expect_err("contradictory provider identity must fail closed")
                .contains("contradicting bound effective_model")
        );
    }

    #[tokio::test]
    async fn active_host_binding_blocks_direct_client_bypass() {
        let client = OllamaClient::new(OllamaConfig {
            model: "qwen2.5:1.5b".into(),
            ..OllamaConfig::default()
        });
        let binding =
            crate::company_os::host_model_binding::HostModelBinding::company_adopted_fallback(
                "openrouter/qwen3-coder",
            )
            .unwrap();
        let result = crate::company_os::model_gateway::with_host_model_binding(binding, async {
            client.generate("must not reach a provider").await
        })
        .await;
        // The fence must fail *closed*. `fallback_result` deliberately keeps the
        // diagnostic in telemetry and returns an EMPTY text whenever a host
        // model binding is active: a synthetic `[FALLBACK: ...]` string would
        // read as a provider answer to any harness that only inspects `text`,
        // and the immutable receipt would then claim work no provider did.
        // Asserting the reason appears in `text` would demand exactly the
        // behaviour that design forbids, so assert the contract instead.
        assert!(
            result.timed_out,
            "bypass must be fenced, got: {:?}",
            result.text
        );
        assert!(
            result.text.is_empty(),
            "a bound run must not surface a synthetic assistant message, got: {:?}",
            result.text
        );
    }

    #[test]
    fn test_parse_mode() {
        assert_eq!(CouncilPromptBuilder::parse_mode("Simple"), "Simple");
        assert_eq!(
            CouncilPromptBuilder::parse_mode("Orchestrate"),
            "Orchestrate"
        );
        assert_eq!(CouncilPromptBuilder::parse_mode("LLM mode"), "LLM");
        assert_eq!(CouncilPromptBuilder::parse_mode("unknown"), "Simple");
    }

    #[test]
    fn test_parse_decision() {
        assert_eq!(CouncilPromptBuilder::parse_decision("Approve"), "Approve");
        assert_eq!(CouncilPromptBuilder::parse_decision("Reject"), "Reject");
        assert_eq!(CouncilPromptBuilder::parse_decision("Defer"), "Defer");
        assert_eq!(CouncilPromptBuilder::parse_decision("unknown"), "Defer");
    }

    #[tokio::test]
    async fn cloud_chat_rejects_non_http_base_url_before_request() {
        let cfg = CloudConfig {
            base_url: "file:///tmp/openai".to_string(),
            api_key: "test-key".to_string(),
            model_id: "test-model".to_string(),
        };

        let err = call_cloud_chat(&cfg, Vec::new(), 0.0, 16)
            .await
            .unwrap_err();

        assert!(err.contains("only http/https URLs"));
    }
}
