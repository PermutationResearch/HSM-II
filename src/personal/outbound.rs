//! Outbound integrations — fire JSON to a URL (Zapier, Make, Monday incoming webhooks, etc.).

use anyhow::{Context, Result};
use futures_util::StreamExt;
use serde_json::Value;

use crate::harness::redact_secrets;
use crate::tools::security::validate_outbound_url;

const MAX_WEBHOOK_ERROR_BODY_BYTES: usize = 64 * 1024;

async fn response_text_limited(resp: reqwest::Response, max: usize) -> Result<String> {
    if let Some(len) = resp.content_length() {
        if len > max as u64 {
            anyhow::bail!("response body exceeds {max} bytes");
        }
    }
    let mut stream = resp.bytes_stream();
    let mut buf = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.context("webhook body chunk")?;
        if buf.len().saturating_add(chunk.len()) > max {
            anyhow::bail!("response body exceeds {max} bytes");
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(String::from_utf8_lossy(&buf).to_string())
}

/// POST `application/json` to `url`. Short timeout; suitable for background `tokio::spawn`.
pub async fn post_json_webhook(url: &str, payload: &Value) -> Result<()> {
    let url = validate_outbound_url(url).map_err(anyhow::Error::msg)?;
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .context("reqwest client")?;
    let resp = client
        .post(url)
        .json(payload)
        .send()
        .await
        .context("webhook HTTP send")?;
    if resp.status().is_redirection() {
        anyhow::bail!(
            "webhook redirect blocked by outbound policy: HTTP {}",
            resp.status()
        );
    }
    if !resp.status().is_success() {
        let status = resp.status();
        let body = response_text_limited(resp, MAX_WEBHOOK_ERROR_BODY_BYTES)
            .await
            .unwrap_or_default();
        anyhow::bail!(
            "webhook HTTP {status}: {}",
            redact_secrets(&body.chars().take(200).collect::<String>())
        );
    }
    Ok(())
}
