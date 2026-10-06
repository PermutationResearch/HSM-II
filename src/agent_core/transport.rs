//! Transport abstraction - Direct or Proxy

use super::{Message, ModelConfig};
use async_trait::async_trait;
use futures_util::StreamExt;
use serde_json::json;
use std::time::Duration;
use uuid::Uuid;

const MAX_PROXY_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
const PROXY_REQUEST_TIMEOUT: Duration = Duration::from_secs(120);

fn normalize_tool_name(raw: &str) -> Option<String> {
    let lowered = raw.trim().to_ascii_lowercase();
    let normalized = match lowered.as_str() {
        "read" => "read",
        "write" => "write",
        "edit" => "edit",
        "bash" => "bash",
        "grep" => "grep",
        "find" | "glob" => "find",
        "ls" => "ls",
        other if !other.is_empty() => other,
        _ => return None,
    };
    Some(normalized.to_string())
}

fn parse_tool_calls_from_content(content: &str) -> Vec<super::ToolCall> {
    let mut out = Vec::new();

    fn parse_node(node: &serde_json::Value, out: &mut Vec<(String, serde_json::Value)>) {
        if let Some(arr) = node.as_array() {
            for item in arr {
                parse_node(item, out);
            }
            return;
        }
        if let Some(obj) = node.as_object() {
            if let Some(inner) = obj.get("tools") {
                parse_node(inner, out);
            }
            let raw_name = obj
                .get("name")
                .or_else(|| obj.get("tool"))
                .and_then(|v| v.as_str());
            if let Some(name) = raw_name.and_then(normalize_tool_name) {
                let args = obj
                    .get("args")
                    .or_else(|| obj.get("parameters"))
                    .or_else(|| obj.get("input"))
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                out.push((name, args));
            }
        }
    }

    let mut parsed = Vec::new();
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(content.trim()) {
        parse_node(&value, &mut parsed);
    }
    if let Ok(re) = regex::Regex::new(r"(?is)```json\s*(.*?)```") {
        for cap in re.captures_iter(content) {
            if let Some(block) = cap.get(1).map(|m| m.as_str()) {
                if let Ok(value) = serde_json::from_str::<serde_json::Value>(block.trim()) {
                    parse_node(&value, &mut parsed);
                }
            }
        }
    }

    for (name, arguments) in parsed {
        // Each id must be unique for the lifetime of the AgentState it is recorded into
        // (including across a checkpoint/resume boundary), because AgentLoop's replay guard
        // (see AgentState::executed_tool_calls in agent_core/mod.rs and its use in
        // loop_core.rs) caches tool results keyed by this id. A per-response counter that
        // restarts at 1 would let turn N's "tool_1" collide with turn 1's cached "tool_1" and
        // silently replay stale output, so we mint a fresh UUID per call instead of reusing a
        // small sequential id.
        out.push(super::ToolCall {
            id: format!("tool_{}", Uuid::new_v4()),
            name,
            arguments,
        });
    }
    out
}

/// Transport trait for LLM communication
#[async_trait]
pub trait Transport: Send + Sync {
    async fn complete(
        &self,
        messages: &[Message],
        config: &ModelConfig,
    ) -> Result<TransportResponse, TransportError>;
}

/// Build the transport selected by a model configuration.
///
/// `openai-compatible` uses an OpenAI chat-completions endpoint in `api_url`.
/// Ollama remains available when its optional provider feature is compiled.
pub fn transport_for_model_config(config: &ModelConfig) -> Box<dyn Transport> {
    match config.provider.as_str() {
        "ollama" => {
            #[cfg(feature = "ollama-provider")]
            {
                Box::new(DirectTransport::new())
            }
            #[cfg(not(feature = "ollama-provider"))]
            {
                Box::new(UnavailableTransport(
                    "Ollama transport is not compiled; set HSM_AGENT_PROVIDER=openai-compatible and configure HSM_AGENT_API_URL or OPENAI_BASE_URL".to_string(),
                ))
            }
        }
        "openai-compatible" => Box::new(ProxyTransport::new(config.api_url.clone())),
        provider => Box::new(UnavailableTransport(format!(
            "unsupported AgentCore provider `{provider}`; expected `ollama` or `openai-compatible`"
        ))),
    }
}

struct UnavailableTransport(String);

#[async_trait]
impl Transport for UnavailableTransport {
    async fn complete(
        &self,
        _messages: &[Message],
        _config: &ModelConfig,
    ) -> Result<TransportResponse, TransportError> {
        Err(TransportError::ConnectionError(self.0.clone()))
    }
}

/// Transport response
#[derive(Clone, Debug)]
pub struct TransportResponse {
    pub content: String,
    pub tool_calls: Option<Vec<super::ToolCall>>,
    pub usage: Usage,
}

#[derive(Clone, Debug)]
pub struct Usage {
    pub prompt_tokens: u32,
    pub completion_tokens: u32,
    pub total_tokens: u32,
}

/// Transport error
#[derive(Debug, Clone)]
pub enum TransportError {
    ConnectionError(String),
    ModelError(String),
    Timeout,
    SerializationError(String),
}

impl std::fmt::Display for TransportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TransportError::ConnectionError(msg) => write!(f, "Connection error: {}", msg),
            TransportError::ModelError(msg) => write!(f, "Model error: {}", msg),
            TransportError::Timeout => write!(f, "Request timed out"),
            TransportError::SerializationError(msg) => write!(f, "Serialization error: {}", msg),
        }
    }
}

impl std::error::Error for TransportError {}

/// Direct transport - connects directly to LLM API
pub struct DirectTransport;

impl DirectTransport {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait]
impl Transport for DirectTransport {
    async fn complete(
        &self,
        messages: &[Message],
        config: &ModelConfig,
    ) -> Result<TransportResponse, TransportError> {
        #[cfg(feature = "ollama-provider")]
        {
            use ollama_rs::generation::chat::request::ChatMessageRequest;
            use ollama_rs::{
                generation::chat::{ChatMessage, MessageRole},
                Ollama,
            };

            // `Ollama::new` takes the port as a separate argument even though
            // `config.api_url` already embeds one (e.g. "http://localhost:11434").
            // In ollama-rs 0.2.6, `Ollama::new` overwrites any port already present
            // in the url (`url.set_port(port)`), so this must stay equal to the port
            // baked into `api_url`'s default or the two will silently diverge for
            // whichever one wins.
            const OLLAMA_DEFAULT_PORT: u16 = 11434;
            let ollama = Ollama::new(config.api_url.clone(), OLLAMA_DEFAULT_PORT);

            let chat_messages: Vec<ChatMessage> = messages
                .iter()
                .map(|m| {
                    let role = match m.role {
                        super::Role::System => MessageRole::System,
                        super::Role::User => MessageRole::User,
                        super::Role::Assistant => MessageRole::Assistant,
                        super::Role::Tool => MessageRole::Tool,
                    };
                    ChatMessage::new(role, m.content.clone())
                })
                .collect();

            let request = ChatMessageRequest::new(config.model.clone(), chat_messages);

            match ollama.send_chat_messages(request).await {
                Ok(response) => {
                    let tool_calls = parse_tool_calls_from_content(&response.message.content);
                    Ok(TransportResponse {
                        content: response.message.content,
                        tool_calls: if tool_calls.is_empty() {
                            None
                        } else {
                            Some(tool_calls)
                        },
                        usage: Usage {
                            prompt_tokens: 0,
                            completion_tokens: 0,
                            total_tokens: 0,
                        },
                    })
                }
                Err(e) => Err(TransportError::ModelError(format!("{:?}", e))),
            }
        }

        #[cfg(not(feature = "ollama-provider"))]
        {
            let _ = (messages, config);
            Err(TransportError::ConnectionError(
                "direct Ollama transport is not compiled; enable ollama-provider".into(),
            ))
        }
    }
}

impl Default for DirectTransport {
    fn default() -> Self {
        Self::new()
    }
}

/// Proxy transport - connects through a proxy server
#[allow(dead_code)]
pub struct ProxyTransport {
    proxy_url: String,
}

impl ProxyTransport {
    pub fn new(proxy_url: impl Into<String>) -> Self {
        Self {
            proxy_url: proxy_url.into(),
        }
    }
}

#[async_trait]
impl Transport for ProxyTransport {
    async fn complete(
        &self,
        messages: &[Message],
        config: &ModelConfig,
    ) -> Result<TransportResponse, TransportError> {
        let proxy_url = crate::tools::security::validate_outbound_url(&self.proxy_url)
            .map_err(TransportError::ConnectionError)?;
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(PROXY_REQUEST_TIMEOUT)
            .build()
            .map_err(|e| TransportError::ConnectionError(e.to_string()))?;
        let req_messages: Vec<serde_json::Value> = messages
            .iter()
            .map(|m| {
                let role = match m.role {
                    super::Role::System => "system",
                    super::Role::User => "user",
                    super::Role::Assistant => "assistant",
                    super::Role::Tool => "tool",
                };
                json!({
                    "role": role,
                    "content": m.content,
                })
            })
            .collect();

        let body = json!({
            "model": config.model,
            "messages": req_messages,
            "temperature": config.temperature,
            "max_tokens": config.max_tokens,
            "stream": false
        });

        let mut req = client.post(proxy_url).json(&body);
        if let Some(api_key) = &config.api_key {
            req = req.bearer_auth(api_key);
        }

        let resp = req
            .send()
            .await
            .map_err(|e| TransportError::ConnectionError(e.to_string()))?;
        let status = resp.status();
        if status.is_redirection() {
            return Err(TransportError::ConnectionError(format!(
                "proxy redirect blocked by outbound policy: HTTP {status}"
            )));
        }
        let value = read_json_capped(resp).await?;

        if !status.is_success() {
            let msg = value
                .get("error")
                .and_then(|e| e.get("message"))
                .and_then(|m| m.as_str())
                .unwrap_or("proxy request failed");
            return Err(TransportError::ModelError(format!("{} ({})", msg, status)));
        }

        let content = value
            .get("choices")
            .and_then(|c| c.as_array())
            .and_then(|arr| arr.first())
            .and_then(|c| c.get("message"))
            .and_then(|m| m.get("content"))
            .and_then(|c| c.as_str())
            .unwrap_or_default()
            .to_string();

        let usage = Usage {
            prompt_tokens: value
                .get("usage")
                .and_then(|u| u.get("prompt_tokens"))
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as u32,
            completion_tokens: value
                .get("usage")
                .and_then(|u| u.get("completion_tokens"))
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as u32,
            total_tokens: value
                .get("usage")
                .and_then(|u| u.get("total_tokens"))
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as u32,
        };

        let tool_calls = parse_tool_calls_from_content(&content);
        Ok(TransportResponse {
            content,
            tool_calls: if tool_calls.is_empty() {
                None
            } else {
                Some(tool_calls)
            },
            usage,
        })
    }
}

async fn read_json_capped(
    response: reqwest::Response,
) -> Result<serde_json::Value, TransportError> {
    let mut stream = response.bytes_stream();
    let mut out = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| TransportError::ConnectionError(e.to_string()))?;
        if out.len().saturating_add(chunk.len()) > MAX_PROXY_RESPONSE_BYTES {
            return Err(TransportError::SerializationError(format!(
                "proxy response body exceeds {MAX_PROXY_RESPONSE_BYTES} bytes"
            )));
        }
        out.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&out).map_err(|e| TransportError::SerializationError(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    /// AgentLoop's replay guard (`AgentState::executed_tool_calls`) caches tool results keyed
    /// by `ToolCall::id`. If two separate LLM responses (e.g. turn 1 and turn 2 of the same
    /// run) mint overlapping ids, the guard wrongly treats turn 2's tool call as an already-
    /// executed replay of turn 1's and serves turn 1's stale output. Ids must therefore be
    /// unique across calls to `parse_tool_calls_from_content`, not just within one call.
    #[test]
    fn tool_call_ids_are_unique_across_separate_responses() {
        let content = r#"{"tools": [{"name": "read", "args": {}}, {"name": "grep", "args": {}}]}"#;

        let turn_one = parse_tool_calls_from_content(content);
        let turn_two = parse_tool_calls_from_content(content);

        assert_eq!(turn_one.len(), 2);
        assert_eq!(turn_two.len(), 2);

        let turn_one_ids: HashSet<_> = turn_one.iter().map(|tc| tc.id.clone()).collect();
        let turn_two_ids: HashSet<_> = turn_two.iter().map(|tc| tc.id.clone()).collect();

        assert!(
            turn_one_ids.is_disjoint(&turn_two_ids),
            "tool call ids must not repeat across separate responses (turn_one={:?}, turn_two={:?}); \
             a repeated id would make AgentLoop's replay guard serve a stale cached result",
            turn_one_ids,
            turn_two_ids
        );
    }
}
