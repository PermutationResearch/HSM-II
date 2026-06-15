//! Credential Verifier — checks whether a stored credential is still valid
//! before recommending re-authentication.
//!
//! ## Adapters
//!
//! | Adapter | What it does |
//! |---|---|
//! | `Http` | GET to a URL with the credential as a Bearer token; expects 2xx |
//! | `Supabase` | POST to `<url>/rest/v1/` with `apikey` header; any non-401/403 = valid |
//! | `AnthropicKey` | POST to `/v1/messages` with a tiny request; 200/529 = valid, 401 = invalid |
//! | `OpenAiKey` | GET `/v1/models` with Bearer; 200 = valid |
//! | `EnvPresent` | Checks that the named env var is non-empty (offline, no network) |
//!
//! All adapters are synchronous-friendly via `tokio::runtime::Handle::current`.
//! The CLI drives them from an async context.

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::tools::security::validate_outbound_url;

// ---------------------------------------------------------------------------
// Public types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "adapter")]
pub enum Adapter {
    /// Generic HTTP check — sends `Authorization: Bearer <secret>` to `url`.
    Http { url: String },
    /// Supabase REST ping — sends `apikey: <secret>` header.
    Supabase { url: String },
    /// Anthropic API key check.
    AnthropicKey,
    /// OpenAI API key check.
    OpenAiKey,
    /// Just checks the env var is set (no network).
    EnvPresent { var_name: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VerifyResult {
    pub cred_name: String,
    pub adapter: String,
    pub valid: bool,
    pub status_code: Option<u16>,
    pub message: String,
    pub checked_at: DateTime<Utc>,
    /// If false, caller should trigger re-auth.
    pub recommend_reauth: bool,
}

impl VerifyResult {
    fn ok(cred_name: &str, adapter: &str, code: u16, msg: &str) -> Self {
        Self {
            cred_name: cred_name.to_string(),
            adapter: adapter.to_string(),
            valid: true,
            status_code: Some(code),
            message: msg.to_string(),
            checked_at: Utc::now(),
            recommend_reauth: false,
        }
    }

    fn fail(cred_name: &str, adapter: &str, code: Option<u16>, msg: &str) -> Self {
        Self {
            cred_name: cred_name.to_string(),
            adapter: adapter.to_string(),
            valid: false,
            status_code: code,
            message: msg.to_string(),
            checked_at: Utc::now(),
            recommend_reauth: true,
        }
    }
}

// ---------------------------------------------------------------------------
// Verify
// ---------------------------------------------------------------------------

/// Verify `secret` against `adapter` for a credential named `cred_name`.
///
/// This is `async` because the HTTP adapters use `reqwest`.
pub async fn verify(cred_name: &str, secret: &str, adapter: &Adapter) -> Result<VerifyResult> {
    match adapter {
        Adapter::Http { url } => verify_http(cred_name, secret, url).await,
        Adapter::Supabase { url } => verify_supabase(cred_name, secret, url).await,
        Adapter::AnthropicKey => verify_anthropic(cred_name, secret).await,
        Adapter::OpenAiKey => verify_openai(cred_name, secret).await,
        Adapter::EnvPresent { var_name } => Ok(verify_env_present(cred_name, var_name)),
    }
}

/// Parse an adapter specifier from a CLI string.
///
/// Supported formats:
/// - `http:<url>`
/// - `supabase:<url>`
/// - `anthropic`
/// - `openai`
/// - `env:<VAR_NAME>`
pub fn parse_adapter(s: &str) -> Result<Adapter> {
    if let Some(url) = s.strip_prefix("http:") {
        return Ok(Adapter::Http {
            url: url.to_string(),
        });
    }
    if let Some(url) = s.strip_prefix("supabase:") {
        return Ok(Adapter::Supabase {
            url: url.to_string(),
        });
    }
    if let Some(var) = s.strip_prefix("env:") {
        return Ok(Adapter::EnvPresent {
            var_name: var.to_string(),
        });
    }
    match s {
        "anthropic" | "anthropic-key" => Ok(Adapter::AnthropicKey),
        "openai" | "openai-key" => Ok(Adapter::OpenAiKey),
        other => anyhow::bail!(
            "unknown adapter '{other}'. Use: http:<url>, supabase:<url>, anthropic, openai, env:<VAR>"
        ),
    }
}

// ---------------------------------------------------------------------------
// Adapter implementations
// ---------------------------------------------------------------------------

async fn verify_http(cred_name: &str, secret: &str, url: &str) -> Result<VerifyResult> {
    let url = validate_outbound_url(url).map_err(anyhow::Error::msg)?;
    let url_for_error = url.to_string();
    let client = verifier_client(std::time::Duration::from_secs(10))?;

    let resp = client
        .get(url)
        .header("Authorization", format!("Bearer {secret}"))
        .send()
        .await
        .with_context(|| format!("GET {url_for_error}"))?;

    let code = resp.status().as_u16();
    if resp.status().is_success() {
        Ok(VerifyResult::ok(cred_name, "http", code, "200 OK"))
    } else if code == 401 || code == 403 {
        Ok(VerifyResult::fail(
            cred_name,
            "http",
            Some(code),
            &format!("HTTP {code} — credential rejected"),
        ))
    } else {
        Ok(VerifyResult::fail(
            cred_name,
            "http",
            Some(code),
            &format!("HTTP {code} — verifier endpoint did not accept the credential"),
        ))
    }
}

async fn verify_supabase(cred_name: &str, secret: &str, base_url: &str) -> Result<VerifyResult> {
    let base = validate_outbound_url(base_url).map_err(anyhow::Error::msg)?;
    let url = base.join("rest/v1/").context("build Supabase REST URL")?;
    let url_for_error = url.to_string();
    let client = verifier_client(std::time::Duration::from_secs(10))?;

    let resp = client
        .get(url)
        .header("apikey", secret)
        .header("Authorization", format!("Bearer {secret}"))
        .send()
        .await
        .with_context(|| format!("Supabase ping {url_for_error}"))?;

    let code = resp.status().as_u16();
    match code {
        401 | 403 => Ok(VerifyResult::fail(
            cred_name,
            "supabase",
            Some(code),
            "Supabase rejected the key — invalid or revoked",
        )),
        _ => Ok(VerifyResult::ok(
            cred_name,
            "supabase",
            code,
            &format!("Supabase responded {code}"),
        )),
    }
}

async fn verify_anthropic(cred_name: &str, secret: &str) -> Result<VerifyResult> {
    let client = verifier_client(std::time::Duration::from_secs(15))?;

    // Minimal valid request — single token, will be fast.
    let body = serde_json::json!({
        "model": "claude-haiku-20240307",
        "max_tokens": 1,
        "messages": [{"role": "user", "content": "hi"}]
    });

    let resp = client
        .post("https://api.anthropic.com/v1/messages")
        .header("x-api-key", secret)
        .header("anthropic-version", "2023-06-01")
        .header("content-type", "application/json")
        .json(&body)
        .send()
        .await
        .context("Anthropic API ping")?;

    let code = resp.status().as_u16();
    match code {
        200 | 529 => Ok(VerifyResult::ok(
            cred_name,
            "anthropic",
            code,
            "Anthropic API key accepted",
        )),
        401 => Ok(VerifyResult::fail(
            cred_name,
            "anthropic",
            Some(401),
            "Anthropic rejected the key — invalid or revoked",
        )),
        _ => Ok(VerifyResult {
            cred_name: cred_name.to_string(),
            adapter: "anthropic".to_string(),
            valid: true,
            status_code: Some(code),
            message: format!("Anthropic responded {code} — key not rejected"),
            checked_at: Utc::now(),
            recommend_reauth: false,
        }),
    }
}

async fn verify_openai(cred_name: &str, secret: &str) -> Result<VerifyResult> {
    let client = verifier_client(std::time::Duration::from_secs(10))?;

    let resp = client
        .get("https://api.openai.com/v1/models")
        .header("Authorization", format!("Bearer {secret}"))
        .send()
        .await
        .context("OpenAI models ping")?;

    let code = resp.status().as_u16();
    match code {
        200 => Ok(VerifyResult::ok(
            cred_name,
            "openai",
            200,
            "OpenAI key valid",
        )),
        401 => Ok(VerifyResult::fail(
            cred_name,
            "openai",
            Some(401),
            "OpenAI rejected the key — invalid or revoked",
        )),
        _ => Ok(VerifyResult {
            cred_name: cred_name.to_string(),
            adapter: "openai".to_string(),
            valid: true,
            status_code: Some(code),
            message: format!("OpenAI responded {code} — key not rejected"),
            checked_at: Utc::now(),
            recommend_reauth: false,
        }),
    }
}

fn verify_env_present(cred_name: &str, var_name: &str) -> VerifyResult {
    match std::env::var(var_name) {
        Ok(v) if !v.is_empty() => VerifyResult::ok(
            cred_name,
            "env",
            0,
            &format!("${var_name} is set ({} chars)", v.len()),
        ),
        _ => VerifyResult::fail(
            cred_name,
            "env",
            None,
            &format!("${var_name} is not set or empty"),
        ),
    }
}

fn verifier_client(timeout: std::time::Duration) -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .timeout(timeout)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .context("build HTTP client")
}
