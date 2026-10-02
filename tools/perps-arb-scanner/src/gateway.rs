//! One public endpoint for everything: Arb Radar fronts the Robinhood Chain
//! data service (`website-clones/robinhoodtrenches-clone`, its read-only
//! `/mcp` and `/api/*`), which stays private on loopback.
//!
//! - `/mcp` lists Arb Radar's tools plus the upstream's, and forwards calls to
//!   tools Arb Radar does not have. Local tools always win a name clash.
//! - `GET /v1/chain/{path}` proxies `GET {upstream}/api/{path}`.
//!
//! Both sit behind Arb Radar's own auth (API keys or stake-for-access), so one
//! key covers all of it. An upstream outage degrades to tool errors and 502s;
//! Arb Radar's own tools keep working.

use anyhow::{bail, Context, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    sync::Mutex,
    time::{Duration, Instant},
};

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct GatewayConfig {
    /// Base URL of the Robinhood Chain data service, e.g. http://127.0.0.1:8123.
    pub trenches_url: String,
    pub timeout_ms: u64,
    /// How long the upstream tool list is reused.
    pub tools_ttl_secs: u64,
}

impl Default for GatewayConfig {
    fn default() -> Self {
        Self {
            trenches_url: "http://127.0.0.1:8123".to_owned(),
            timeout_ms: 30_000,
            tools_ttl_secs: 60,
        }
    }
}

pub struct Upstream {
    http: reqwest::Client,
    base: String,
    ttl: Duration,
    tools: Mutex<Option<(Instant, Vec<Value>)>>,
}

impl Upstream {
    pub fn new(config: &GatewayConfig) -> Result<Self> {
        Ok(Self {
            http: reqwest::Client::builder()
                .timeout(Duration::from_millis(config.timeout_ms))
                .build()?,
            base: config.trenches_url.trim_end_matches('/').to_owned(),
            ttl: Duration::from_secs(config.tools_ttl_secs),
            tools: Mutex::new(None),
        })
    }

    async fn rpc(&self, method: &str, params: Value) -> Result<Value> {
        let response: Value = self
            .http
            .post(format!("{}/mcp", self.base))
            .header("accept", "application/json, text/event-stream")
            .json(&json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}))
            .send()
            .await
            .context("Robinhood Chain service unreachable")?
            .error_for_status()
            .context("Robinhood Chain service refused the call")?
            .json()
            .await
            .context("Robinhood Chain service answered with invalid JSON")?;
        if let Some(error) = response.get("error") {
            bail!("Robinhood Chain service: {error}");
        }
        Ok(response["result"].clone())
    }

    /// The upstream's tools, labelled with their source; empty when it is down.
    pub async fn tools(&self) -> Vec<Value> {
        if let Some((at, tools)) = lock(&self.tools).as_ref() {
            if at.elapsed() < self.ttl {
                return tools.clone();
            }
        }
        let Ok(result) = self.rpc("tools/list", json!({})).await else {
            return lock(&self.tools)
                .as_ref()
                .map(|(_, tools)| tools.clone())
                .unwrap_or_default();
        };
        let tools: Vec<Value> = result["tools"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .map(|mut tool| {
                let description = tool["description"].as_str().unwrap_or_default().to_owned();
                tool["description"] = json!(format!("[Robinhood Chain] {description}"));
                tool
            })
            .collect();
        *lock(&self.tools) = Some((Instant::now(), tools.clone()));
        tools
    }

    /// The upstream's `tools/call` result as-is, or a tool error the model can read.
    pub async fn call(&self, name: &str, arguments: &Value) -> Value {
        match self
            .rpc("tools/call", json!({"name": name, "arguments": arguments}))
            .await
        {
            Ok(result) => result,
            Err(error) => json!({
                "content": [{"type": "text", "text": format!("{name} failed: {error:#}")}],
                "isError": true,
            }),
        }
    }

    /// `GET {upstream}/api/{path}?{query}`: status, content type and body.
    pub async fn get_api(&self, path: &str, query: Option<&str>) -> Result<(u16, String, Vec<u8>)> {
        if !valid_path(path) {
            bail!("invalid path");
        }
        let url = match query {
            Some(query) if !query.is_empty() => format!("{}/api/{path}?{query}", self.base),
            _ => format!("{}/api/{path}", self.base),
        };
        let response = self
            .http
            .get(&url)
            .send()
            .await
            .context("Robinhood Chain service unreachable")?;
        let status = response.status().as_u16();
        let content_type = response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("application/json")
            .to_owned();
        Ok((status, content_type, response.bytes().await?.to_vec()))
    }
}

/// Only plain API paths are proxied: no traversal, no account routes.
fn valid_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 200
        && !path.contains("..")
        && !path.starts_with("account")
        && path
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '-' | '_' | '.'))
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_read_paths_are_proxied() {
        for ok in ["stocks", "stocks/flow", "token-trail/0xab12", "verify/0xab"] {
            assert!(valid_path(ok), "{ok}");
        }
        for bad in [
            "",
            "../secret",
            "account/me",
            "account/balances",
            "x?y=1",
            "a b",
            "stocks/%2e%2e",
        ] {
            assert!(!valid_path(bad), "{bad}");
        }
    }
}
