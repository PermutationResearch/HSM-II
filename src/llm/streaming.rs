//! Provider streaming parsers (SSE + Ollama NDJSON) for [`super::client::LlmClient::chat_stream`].
//!
//! Conformance contract (runtime program Task 15, verified by
//! `tests/provider_streaming_conformance.rs`):
//! - multi-byte UTF-8 sequences split across network chunks reassemble;
//! - partial tool-call JSON is emitted as ordered fragments that concatenate
//!   into the complete arguments;
//! - thinking/reasoning text is separated from answer text, never mixed;
//! - usage is accounted per provider (OpenAI final chunk, Anthropic
//!   `message_start` input + `message_delta` output, Ollama eval counts);
//! - EOF before the provider's terminal marker is an error, never a
//!   fabricated `Done`;
//! - business logic consumes only the normalized [`LlmStreamEvent`] — all
//!   provider-specific branching stays inside this module.

use std::pin::Pin;

use async_stream::try_stream;
use futures_util::Stream;
use futures_util::StreamExt;
use serde_json::Value;

use super::client::{anthropic_usage, LlmProvider, PromptTokensDetails, Usage};

/// One chunk from an upstream streaming chat completion.
#[derive(Clone, Debug)]
pub enum LlmStreamEvent {
    Delta {
        text: String,
    },
    /// Provider-separated reasoning text. Never merged into `Delta`.
    Thinking {
        text: String,
    },
    /// Incremental tool-call fragment. Fragments sharing an `index`
    /// concatenate, in arrival order, into the complete JSON arguments.
    /// `id`/`name` are present on the fragment that opens the call.
    ToolCallDelta {
        index: usize,
        id: Option<String>,
        name: Option<String>,
        arguments_fragment: String,
    },
    Done {
        model: String,
        usage: Option<Usage>,
        provider: LlmProvider,
    },
}

fn take_line(buf: &mut String) -> Option<String> {
    if let Some(i) = buf.find('\n') {
        let line = buf[..i].to_string();
        buf.drain(..=i);
        Some(line)
    } else {
        None
    }
}

/// Append `chunk` to `pending` and drain the longest valid UTF-8 prefix.
/// An incomplete multi-byte tail stays buffered for the next chunk; truly
/// invalid bytes are replaced with U+FFFD so the stream cannot wedge.
fn drain_valid_utf8(pending: &mut Vec<u8>, chunk: &[u8]) -> String {
    pending.extend_from_slice(chunk);
    let mut out = String::new();
    loop {
        match std::str::from_utf8(pending) {
            Ok(s) => {
                out.push_str(s);
                pending.clear();
                break;
            }
            Err(e) => {
                let valid = e.valid_up_to();
                out.push_str(std::str::from_utf8(&pending[..valid]).expect("validated prefix"));
                match e.error_len() {
                    Some(bad) => {
                        out.push('\u{FFFD}');
                        pending.drain(..valid + bad);
                    }
                    None => {
                        // Incomplete tail — keep for the next chunk.
                        pending.drain(..valid);
                        break;
                    }
                }
            }
        }
    }
    out
}

fn usage_from_openai_json(u: &Value) -> Usage {
    Usage {
        prompt_tokens: u["prompt_tokens"].as_u64().unwrap_or(0) as usize,
        completion_tokens: u["completion_tokens"].as_u64().unwrap_or(0) as usize,
        total_tokens: u["total_tokens"].as_u64().unwrap_or(0) as usize,
        prompt_tokens_details: PromptTokensDetails::from_openai_usage(u),
    }
}

/// Ollama may send either incremental tokens or growing cumulative `message.content`; this returns
/// only the new suffix and keeps `prev_total` in sync for the next chunk.
fn ollama_content_delta(prev_total: &mut String, current: &str) -> Option<String> {
    if current.is_empty() {
        return None;
    }
    let delta = if current.starts_with(prev_total.as_str()) && current.len() >= prev_total.len() {
        current[prev_total.len()..].to_string()
    } else {
        current.to_string()
    };
    if current.starts_with(prev_total.as_str()) && current.len() >= prev_total.len() {
        prev_total.clear();
        prev_total.push_str(current);
    } else {
        prev_total.push_str(current);
    }
    if delta.is_empty() {
        None
    } else {
        Some(delta)
    }
}

/// OpenAI / OpenRouter-compatible `data: {json}` SSE from any byte-chunk stream.
pub fn openai_sse_events<S, B, E>(
    bytes: S,
    provider: LlmProvider,
) -> Pin<Box<dyn Stream<Item = anyhow::Result<LlmStreamEvent>> + Send>>
where
    S: Stream<Item = Result<B, E>> + Send + 'static,
    B: AsRef<[u8]> + Send + 'static,
    E: std::error::Error + Send + Sync + 'static,
{
    Box::pin(try_stream! {
        let mut pending = Vec::new();
        let mut buf = String::new();
        let mut bytes = std::pin::pin!(bytes);
        let mut model = String::new();
        let mut last_usage: Option<Usage> = None;

        while let Some(chunk) = bytes.next().await {
            let chunk = chunk?;
            buf.push_str(&drain_valid_utf8(&mut pending, chunk.as_ref()));
            while let Some(line) = take_line(&mut buf) {
                let t = line.trim_end_matches('\r').trim();
                if t.is_empty() || t.starts_with(':') {
                    continue;
                }
                let rest = if let Some(r) = t.strip_prefix("data:") {
                    r.trim()
                } else {
                    continue;
                };
                if rest == "[DONE]" {
                    yield LlmStreamEvent::Done {
                        model: model.clone(),
                        usage: last_usage.clone(),
                        provider: provider.clone(),
                    };
                    return;
                }
                let v: Value = serde_json::from_str(rest)?;
                if model.is_empty() {
                    if let Some(m) = v["model"].as_str() {
                        model = m.to_string();
                    }
                }
                if let Some(u) = v.get("usage") {
                    if !u.is_null() {
                        last_usage = Some(usage_from_openai_json(u));
                    }
                }
                let delta = &v["choices"][0]["delta"];
                if let Some(s) = delta["content"].as_str() {
                    if !s.is_empty() {
                        yield LlmStreamEvent::Delta {
                            text: s.to_string(),
                        };
                    }
                }
                // OpenRouter/DeepSeek-style separated reasoning channel.
                if let Some(s) = delta["reasoning_content"]
                    .as_str()
                    .or_else(|| delta["reasoning"].as_str())
                {
                    if !s.is_empty() {
                        yield LlmStreamEvent::Thinking {
                            text: s.to_string(),
                        };
                    }
                }
                if let Some(tool_calls) = delta["tool_calls"].as_array() {
                    for tc in tool_calls {
                        let index = tc["index"].as_u64().unwrap_or(0) as usize;
                        let id = tc["id"].as_str().map(str::to_owned);
                        let name = tc["function"]["name"].as_str().map(str::to_owned);
                        let arguments_fragment =
                            tc["function"]["arguments"].as_str().unwrap_or("").to_string();
                        if id.is_some() || name.is_some() || !arguments_fragment.is_empty() {
                            yield LlmStreamEvent::ToolCallDelta {
                                index,
                                id,
                                name,
                                arguments_fragment,
                            };
                        }
                    }
                }
            }
        }
        // EOF without `data: [DONE]` — an incomplete response, not success.
        Err(anyhow::anyhow!(
            "provider stream ended before [DONE] terminal marker"
        ))?;
    })
}

/// OpenAI / OpenRouter-compatible `data: {json}` SSE.
pub fn openai_sse_stream(
    response: reqwest::Response,
    provider: LlmProvider,
) -> Pin<Box<dyn Stream<Item = anyhow::Result<LlmStreamEvent>> + Send>> {
    openai_sse_events(response.bytes_stream(), provider)
}

/// Anthropic messages SSE (`event:` + `data:` lines) from any byte-chunk stream.
pub fn anthropic_sse_events<S, B, E>(
    bytes: S,
) -> Pin<Box<dyn Stream<Item = anyhow::Result<LlmStreamEvent>> + Send>>
where
    S: Stream<Item = Result<B, E>> + Send + 'static,
    B: AsRef<[u8]> + Send + 'static,
    E: std::error::Error + Send + Sync + 'static,
{
    Box::pin(try_stream! {
        let mut pending = Vec::new();
        let mut buf = String::new();
        let mut bytes = std::pin::pin!(bytes);
        let mut model = String::new();
        let mut start_usage = Value::Null;
        let mut output_tokens = 0usize;
        let mut saw_usage = false;
        let mut pending_event: Option<String> = None;

        while let Some(chunk) = bytes.next().await {
            let chunk = chunk?;
            buf.push_str(&drain_valid_utf8(&mut pending, chunk.as_ref()));
            while let Some(line) = take_line(&mut buf) {
                let t = line.trim_end_matches('\r').trim();
                if t.is_empty() {
                    continue;
                }
                if let Some(ev) = t.strip_prefix("event:") {
                    pending_event = Some(ev.trim().to_string());
                    continue;
                }
                if let Some(d) = t.strip_prefix("data:") {
                    let data = d.trim();
                    let v: Value = serde_json::from_str(data)?;
                    let ev = pending_event.take();
                    let kind = v["type"]
                        .as_str()
                        .map(str::to_owned)
                        .or(ev);
                    match kind.as_deref() {
                        Some("content_block_start") => {
                            let block = &v["content_block"];
                            if block["type"].as_str() == Some("tool_use") {
                                yield LlmStreamEvent::ToolCallDelta {
                                    index: v["index"].as_u64().unwrap_or(0) as usize,
                                    id: block["id"].as_str().map(str::to_owned),
                                    name: block["name"].as_str().map(str::to_owned),
                                    arguments_fragment: String::new(),
                                };
                            }
                        }
                        Some("content_block_delta") => {
                            let delta = &v["delta"];
                            if let Some(text) = delta["text"].as_str() {
                                if !text.is_empty() {
                                    yield LlmStreamEvent::Delta {
                                        text: text.to_string(),
                                    };
                                }
                            }
                            if let Some(text) = delta["thinking"].as_str() {
                                if !text.is_empty() {
                                    yield LlmStreamEvent::Thinking {
                                        text: text.to_string(),
                                    };
                                }
                            }
                            if let Some(fragment) = delta["partial_json"].as_str() {
                                if !fragment.is_empty() {
                                    yield LlmStreamEvent::ToolCallDelta {
                                        index: v["index"].as_u64().unwrap_or(0) as usize,
                                        id: None,
                                        name: None,
                                        arguments_fragment: fragment.to_string(),
                                    };
                                }
                            }
                        }
                        Some("message_start") => {
                            if let Some(m) = v["message"]["model"].as_str() {
                                model = m.to_string();
                            }
                            if v["message"]["usage"]["input_tokens"].as_u64().is_some() {
                                start_usage = v["message"]["usage"].clone();
                                saw_usage = true;
                            }
                        }
                        Some("message_delta") => {
                            if let Some(n) = v["usage"]["output_tokens"].as_u64() {
                                output_tokens = n as usize;
                                saw_usage = true;
                            }
                        }
                        Some("message_stop") => {
                            let usage = saw_usage
                                .then(|| anthropic_usage(&start_usage, output_tokens));
                            yield LlmStreamEvent::Done {
                                model: model.clone(),
                                usage,
                                provider: LlmProvider::Anthropic,
                            };
                            return;
                        }
                        _ => {}
                    }
                }
            }
        }
        // EOF without `message_stop` — an incomplete response, not success.
        Err(anyhow::anyhow!(
            "provider stream ended before message_stop terminal marker"
        ))?;
    })
}

/// Anthropic messages SSE (`event:` + `data:` lines).
pub fn anthropic_sse_stream(
    response: reqwest::Response,
) -> Pin<Box<dyn Stream<Item = anyhow::Result<LlmStreamEvent>> + Send>> {
    anthropic_sse_events(response.bytes_stream())
}

/// Ollama `/api/chat` with `stream: true` — newline-delimited JSON — from any
/// byte-chunk stream.
pub fn ollama_ndjson_events<S, B, E>(
    bytes: S,
) -> Pin<Box<dyn Stream<Item = anyhow::Result<LlmStreamEvent>> + Send>>
where
    S: Stream<Item = Result<B, E>> + Send + 'static,
    B: AsRef<[u8]> + Send + 'static,
    E: std::error::Error + Send + Sync + 'static,
{
    Box::pin(try_stream! {
        let mut pending = Vec::new();
        let mut buf = String::new();
        let mut bytes = std::pin::pin!(bytes);
        let mut model = String::new();
        let mut ollama_prev_content = String::new();

        while let Some(chunk) = bytes.next().await {
            let chunk = chunk?;
            buf.push_str(&drain_valid_utf8(&mut pending, chunk.as_ref()));
            while let Some(line) = take_line(&mut buf) {
                let t = line.trim_end_matches('\r').trim();
                if t.is_empty() {
                    continue;
                }
                let v: Value = serde_json::from_str(t)?;
                if model.is_empty() {
                    if let Some(m) = v["model"].as_str() {
                        model = m.to_string();
                    }
                }
                if let Some(s) = v["message"]["thinking"].as_str() {
                    if !s.is_empty() {
                        yield LlmStreamEvent::Thinking {
                            text: s.to_string(),
                        };
                    }
                }
                if let Some(s) = v["message"]["content"].as_str() {
                    if let Some(d) = ollama_content_delta(&mut ollama_prev_content, s) {
                        yield LlmStreamEvent::Delta { text: d };
                    }
                }
                if v["done"].as_bool() == Some(true) {
                    let prompt = v["prompt_eval_count"].as_u64();
                    let completion = v["eval_count"].as_u64();
                    let usage = if prompt.is_some() || completion.is_some() {
                        let p = prompt.unwrap_or(0) as usize;
                        let c = completion.unwrap_or(0) as usize;
                        Some(Usage {
                            prompt_tokens: p,
                            completion_tokens: c,
                            total_tokens: p + c,
                            ..Default::default()
                        })
                    } else {
                        None
                    };
                    yield LlmStreamEvent::Done {
                        model: model.clone(),
                        usage,
                        provider: LlmProvider::Ollama,
                    };
                    return;
                }
            }
        }
        // EOF without a `done: true` frame — an incomplete response, not success.
        Err(anyhow::anyhow!(
            "provider stream ended before done terminal frame"
        ))?;
    })
}

/// Ollama `/api/chat` with `stream: true` — newline-delimited JSON.
pub fn ollama_ndjson_stream(
    response: reqwest::Response,
) -> Pin<Box<dyn Stream<Item = anyhow::Result<LlmStreamEvent>> + Send>> {
    ollama_ndjson_events(response.bytes_stream())
}

#[cfg(test)]
mod tests {
    use super::{drain_valid_utf8, ollama_content_delta};

    #[test]
    fn ollama_incremental_chunks() {
        let mut p = String::new();
        assert_eq!(ollama_content_delta(&mut p, "He").as_deref(), Some("He"));
        assert_eq!(p, "He");
        assert_eq!(ollama_content_delta(&mut p, "llo").as_deref(), Some("llo"));
        assert_eq!(p, "Hello");
    }

    #[test]
    fn ollama_cumulative_chunks() {
        let mut p = String::new();
        assert_eq!(ollama_content_delta(&mut p, "He").as_deref(), Some("He"));
        assert_eq!(
            ollama_content_delta(&mut p, "Hello").as_deref(),
            Some("llo")
        );
        assert_eq!(p, "Hello");
    }

    #[test]
    fn ollama_single_shot() {
        let mut p = String::new();
        assert_eq!(
            ollama_content_delta(&mut p, "Hello").as_deref(),
            Some("Hello")
        );
        assert_eq!(ollama_content_delta(&mut p, "").as_deref(), None);
    }

    #[test]
    fn utf8_tail_is_carried_across_chunks() {
        let text = "a🚀b";
        let bytes = text.as_bytes();
        let mut pending = Vec::new();
        let first = drain_valid_utf8(&mut pending, &bytes[..3]); // splits the emoji
        assert_eq!(first, "a");
        assert!(!pending.is_empty());
        let second = drain_valid_utf8(&mut pending, &bytes[3..]);
        assert_eq!(second, "🚀b");
        assert!(pending.is_empty());
    }

    #[test]
    fn invalid_utf8_is_replaced_not_wedged() {
        let mut pending = Vec::new();
        let out = drain_valid_utf8(&mut pending, &[b'a', 0xFF, b'b']);
        assert_eq!(out, "a\u{FFFD}b");
        assert!(pending.is_empty());
    }
}
