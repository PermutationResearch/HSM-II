//! Read-only credential evidence from the current server's worker provider.
//! This does not prove quota, model access, or successful worker execution.

use chrono::{DateTime, Utc};
use reqwest::{Client, StatusCode};
use serde::Serialize;
use serde_json::Value;
use std::time::Duration;

const OPENROUTER_KEY_ENDPOINT: &str = "https://openrouter.ai/api/v1/key";
const MAX_RESPONSE_BYTES: usize = 64 * 1024;

#[derive(Debug, Serialize)]
pub(super) struct CredentialObservation {
    status: &'static str,
    message: &'static str,
    source: &'static str,
    observed_at: DateTime<Utc>,
}

fn observation(
    status: &'static str,
    message: &'static str,
    source: &'static str,
) -> CredentialObservation {
    CredentialObservation {
        status,
        message,
        source,
        observed_at: Utc::now(),
    }
}

pub(super) async fn current_worker_credentials() -> CredentialObservation {
    let runtime = crate::company_os::agent_runtime::agent_runtime_status_json();
    let worker = &runtime["worker"];
    if worker["execute_worker"].as_bool() != Some(true) {
        return observation(
            "unknown",
            "Workers are managed by the host; verify credentials in the host provider settings",
            "live_worker_provider_credential",
        );
    }
    if worker["primary_provider"].as_str() != Some("openrouter") {
        return observation("unknown", "The current worker provider has no read-only credential probe; run a governed worker check", "live_worker_provider_credential");
    }
    // Match LlmClient::try_openrouter exactly. A legacy alias or a human login
    // credential is not evidence of the credential the worker will send.
    let key = std::env::var("OPENROUTER_API_KEY").ok();
    let Some(key) = key.filter(|key| !key.trim().is_empty()) else {
        return observation("failed", "The running server has no OpenRouter worker API key; configure it and restart the worker service", "live_worker_provider_credential");
    };
    if std::env::var("OPENROUTER_API_BASE")
        .ok()
        .is_some_and(|base| base.trim_end_matches('/') != "https://openrouter.ai/api/v1")
    {
        return observation("unknown", "The worker uses a custom OpenRouter endpoint; verify that endpoint's credentials with a governed worker check", "live_worker_provider_credential");
    }
    probe_openrouter_key(&key, OPENROUTER_KEY_ENDPOINT).await
}

async fn probe_openrouter_key(key: &str, endpoint: &str) -> CredentialObservation {
    let unknown = || {
        observation("unknown", "OpenRouter worker credentials could not be checked; retry when the provider is reachable", "live_worker_provider_credential")
    };
    let Ok(client) = Client::builder()
        .timeout(Duration::from_secs(5))
        .redirect(reqwest::redirect::Policy::none())
        .build()
    else {
        return unknown();
    };
    let Ok(mut response) = client.get(endpoint).bearer_auth(key).send().await else {
        return unknown();
    };
    match response.status() {
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => return observation("failed", "OpenRouter rejected the running server's worker API key; replace the worker credential and restart its service", "live_worker_provider_credential"),
        status if !status.is_success() => return unknown(),
        _ => {}
    }
    let mut body = Vec::new();
    loop {
        match response.chunk().await {
            Ok(Some(chunk)) if body.len() + chunk.len() <= MAX_RESPONSE_BYTES => {
                body.extend_from_slice(&chunk)
            }
            Ok(None) => break,
            _ => return unknown(),
        }
    }
    let Ok(payload) = serde_json::from_slice::<Value>(&body) else {
        return unknown();
    };
    let data = &payload["data"];
    if !data["label"].is_string() || !data["is_free_tier"].is_boolean() {
        return unknown();
    }
    observation("verified", "OpenRouter accepted the running server's worker API key; model access, credits, and worker execution are separate checks", "live_worker_provider_credential")
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    async fn check_response(status: u16, body: &str) -> CredentialObservation {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/api/v1/key", listener.local_addr().unwrap());
        let response = format!("HTTP/1.1 {status} Probe\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = vec![0; 4096];
            let length = socket.read(&mut request).await.unwrap();
            let request = String::from_utf8_lossy(&request[..length]).to_ascii_lowercase();
            assert!(
                request.starts_with("get /api/v1/key "),
                "credential checks must be read-only"
            );
            assert!(request.contains("authorization: bearer test-worker-key\r\n"));
            socket.write_all(response.as_bytes()).await.unwrap();
        });
        let result = probe_openrouter_key("test-worker-key", &endpoint).await;
        server.await.unwrap();
        result
    }

    #[tokio::test]
    async fn valid_key_response_verifies_only_credentials_and_redacts_provider_fields() {
        let result = check_response(
            200,
            r#"{"data":{"label":"private-key-label","is_free_tier":false,"limit_remaining":0}}"#,
        )
        .await;
        assert_eq!(result.status, "verified");
        assert!(result.message.contains("credits"));
        let output = serde_json::to_string(&result).unwrap();
        assert!(!output.contains("private-key-label"));
        assert!(!output.contains("test-worker-key"));
    }

    #[tokio::test]
    async fn rejected_key_is_failed_without_exposing_error_body() {
        for status in [401, 403] {
            let result = check_response(status, "private-provider-error").await;
            assert_eq!(result.status, "failed");
            assert!(!serde_json::to_string(&result)
                .unwrap()
                .contains("private-provider-error"));
        }
    }

    #[tokio::test]
    async fn unavailable_or_malformed_provider_is_unknown() {
        for (status, body) in [
            (429, "rate limited"),
            (500, "error"),
            (200, "{}"),
            (200, r#"{"data":{}}"#),
            (200, "bad json"),
        ] {
            assert_eq!(check_response(status, body).await.status, "unknown");
        }
    }

    #[tokio::test]
    async fn oversized_provider_response_is_unknown() {
        assert_eq!(
            check_response(200, &"x".repeat(MAX_RESPONSE_BYTES + 1))
                .await
                .status,
            "unknown"
        );
    }
}
