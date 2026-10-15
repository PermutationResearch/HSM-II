//! Strict evaluation-only HTTP transport. No cache, retries, routing, or tools.
use anyhow::{anyhow, ensure, Result};
use reqwest::{redirect::Policy, Client};
use serde_json::{json, Value};
use std::time::Duration;

#[derive(Clone, Copy)]
pub(super) enum Wire {
    OpenAi,
    Anthropic,
    Ollama,
}

/// One bounded request to the caller's already selected provider. Returned JSON
/// retains the actual provider model; no requested-model substitution occurs.
pub(super) async fn complete(
    wire: Wire,
    base_url: &str,
    api_key: &str,
    model: &str,
    prompt: &str,
) -> Result<Value> {
    ensure!(
        !model.trim().is_empty() && model.len() <= 256,
        "parity_model_invalid"
    );
    ensure!(
        !prompt.trim().is_empty() && prompt.len() <= 64 * 1024,
        "parity_prompt_invalid"
    );
    let client = Client::builder()
        .no_proxy()
        .retry(reqwest::retry::never())
        .redirect(Policy::none())
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(30))
        .build()?;
    let base = base_url.trim_end_matches('/');
    let (path, body) = match wire {
        Wire::OpenAi => (
            "chat/completions",
            json!({"model":model,"messages":[{"role":"user","content":prompt}],"temperature":0.0,"max_tokens":400,"stream":false}),
        ),
        Wire::Anthropic => (
            "messages",
            json!({"model":model,"messages":[{"role":"user","content":prompt}],"temperature":0.0,"max_tokens":400,"stream":false}),
        ),
        Wire::Ollama => (
            "api/chat",
            json!({"model":model,"messages":[{"role":"user","content":prompt}],"options":{"temperature":0.0,"num_predict":400},"stream":false}),
        ),
    };
    let mut request = client.post(format!("{base}/{path}")).json(&body);
    request = match wire {
        Wire::Anthropic => request
            .header("x-api-key", api_key)
            .header("anthropic-version", "2023-06-01"),
        Wire::OpenAi => request.bearer_auth(api_key),
        Wire::Ollama => request,
    };
    // Deliberately one send: no retry, failover, tag discovery, or cache lookup.
    let mut response = request
        .send()
        .await
        .map_err(|_| anyhow!("parity_provider_failed"))?;
    ensure!(response.status().is_success(), "parity_provider_failed");
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| anyhow!("parity_provider_failed"))?
    {
        ensure!(
            bytes.len() + chunk.len() <= 64 * 1024,
            "parity_response_too_large"
        );
        bytes.extend_from_slice(&chunk);
    }
    let value: Value =
        serde_json::from_slice(&bytes).map_err(|_| anyhow!("parity_response_invalid"))?;
    validate(wire, &value)?;
    Ok(value)
}

fn no_tools(message: &Value) -> bool {
    message
        .get("tool_calls")
        .is_none_or(|v| v.is_null() || v.as_array().is_some_and(Vec::is_empty))
        && message.get("function_call").is_none_or(Value::is_null)
        && message.get("refusal").is_none_or(Value::is_null)
}

fn validate(wire: Wire, value: &Value) -> Result<()> {
    ensure!(
        value.get("error").is_none_or(Value::is_null),
        "parity_response_invalid"
    );
    ensure!(
        value["model"]
            .as_str()
            .is_some_and(|s| !s.trim().is_empty() && s.len() <= 256),
        "parity_model_unverified"
    );
    let text = match wire {
        Wire::OpenAi => {
            let choices = value["choices"]
                .as_array()
                .ok_or_else(|| anyhow!("parity_response_invalid"))?;
            ensure!(
                choices.len() == 1 && choices[0]["finish_reason"] == "stop",
                "parity_terminal_invalid"
            );
            let message = &choices[0]["message"];
            ensure!(
                message["role"] == "assistant" && no_tools(message),
                "parity_nontext_response"
            );
            message["content"].as_str()
        }
        Wire::Anthropic => {
            ensure!(
                value["type"] == "message"
                    && value["role"] == "assistant"
                    && value["stop_reason"] == "end_turn",
                "parity_terminal_invalid"
            );
            let content = value["content"]
                .as_array()
                .ok_or_else(|| anyhow!("parity_response_invalid"))?;
            ensure!(
                content.len() == 1 && content[0]["type"] == "text" && no_tools(value),
                "parity_nontext_response"
            );
            content[0]["text"].as_str()
        }
        Wire::Ollama => {
            ensure!(
                value["done"] == true && value["done_reason"] == "stop",
                "parity_terminal_invalid"
            );
            let message = &value["message"];
            ensure!(
                message["role"] == "assistant" && no_tools(message),
                "parity_nontext_response"
            );
            message["content"].as_str()
        }
    };
    ensure!(
        text.is_some_and(|s| !s.trim().is_empty() && s.len() <= 32 * 1024),
        "parity_answer_invalid"
    );
    Ok(())
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread::JoinHandle;

    // Real bounded local HTTP exchange; owned server is always joined by caller.
    pub(crate) fn server(status: u16, body: Value) -> (String, JoinHandle<usize>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let task = std::thread::spawn(move || {
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            let mut calls = 0;
            let mut last_call = None;
            'accept: loop {
                if std::time::Instant::now() >= deadline {
                    break;
                }
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        // macOS can inherit O_NONBLOCK from the listener.
                        // Read/write deadlines require a blocking accepted stream.
                        stream.set_nonblocking(false).unwrap();
                        stream
                            .set_read_timeout(Some(Duration::from_secs(2)))
                            .unwrap();
                        stream
                            .set_write_timeout(Some(Duration::from_secs(2)))
                            .unwrap();
                        let mut data = Vec::new();
                        let mut chunk = [0_u8; 4096];
                        loop {
                            let n = match stream.read(&mut chunk) {
                                Ok(0) if data.is_empty() => continue 'accept,
                                Err(error)
                                    if data.is_empty()
                                        && matches!(
                                            error.kind(),
                                            std::io::ErrorKind::WouldBlock
                                                | std::io::ErrorKind::TimedOut
                                                | std::io::ErrorKind::ConnectionReset
                                        ) =>
                                {
                                    // A port observer may connect without sending
                                    // HTTP. It is not a provider completion call.
                                    continue 'accept;
                                }
                                result => result.unwrap(),
                            };
                            assert!(n > 0);
                            data.extend_from_slice(&chunk[..n]);
                            if let Some(end) = data.windows(4).position(|w| w == b"\r\n\r\n") {
                                let headers = String::from_utf8_lossy(&data[..end]).to_lowercase();
                                // The local desktop preview observer probes newly
                                // opened ports. It is not a provider request.
                                if headers.starts_with("head /preview ")
                                    || headers.starts_with("head / http/")
                                {
                                    write!(
                                        stream,
                                        "HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n"
                                    )
                                    .unwrap();
                                    continue 'accept;
                                }

                                let length: usize = headers
                                    .lines()
                                    .find_map(|l| {
                                        l.strip_prefix("content-length:")
                                            .map(|s| s.trim().parse().unwrap())
                                    })
                                    .unwrap_or_else(|| panic!("missing content length: method={:?}, header names={:?}", headers.lines().next(), headers.lines().skip(1).map(|l| l.split(':').next().unwrap()).collect::<Vec<_>>()));
                                if data.len() >= end + 4 + length {
                                    break;
                                }
                            }
                        }
                        calls += 1;
                        let body = body.to_string();
                        write!(stream,"HTTP/1.1 {status} Fixture\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
                        last_call = Some(std::time::Instant::now());
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                    Err(e) => panic!("fixture accept: {e}"),
                }
                if last_call.is_some_and(|t| t.elapsed() > Duration::from_millis(200))
                    || std::time::Instant::now() > deadline
                {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            calls
        });
        (url, task)
    }

    pub(crate) fn answer() -> Value {
        json!({"model":"observed-model","choices":[{"finish_reason":"stop","message":{"role":"assistant","content":"final answer"}}],"usage":{"prompt_tokens":1,"completion_tokens":2,"total_tokens":3}})
    }

    async fn exchange(wire: Wire, value: Value) -> Result<Value> {
        let (url, task) = server(200, value);
        let result = complete(wire, &url, "fixture-key", "requested-model", "prompt").await;
        assert_eq!(task.join().unwrap(), 1);
        result
    }

    #[tokio::test]
    async fn idle_port_observer_does_not_replace_the_provider_request() {
        let (url, task) = server(200, answer());
        let idle = std::net::TcpStream::connect(url.trim_start_matches("http://")).unwrap();
        let result = complete(
            Wire::OpenAi,
            &url,
            "fixture-key",
            "requested-model",
            "prompt",
        )
        .await;
        drop(idle);
        let calls = task.join().unwrap();
        assert_eq!(
            calls, 1,
            "only the actual provider POST counts as inference"
        );
        assert_eq!(result.unwrap()["model"], "observed-model");
    }

    #[tokio::test]
    async fn parity_http_preserves_actual_model_and_final_text() {
        let v = exchange(Wire::OpenAi, answer()).await.unwrap();
        assert_eq!(v["model"], "observed-model");
        assert_eq!(v["choices"][0]["message"]["content"], "final answer");
    }

    #[tokio::test]
    async fn parity_http_rejects_truncated_missing_and_failed_terminals() {
        for terminal in [
            json!("length"),
            json!(null),
            json!("content_filter"),
            json!("tool_calls"),
        ] {
            let mut v = answer();
            v["choices"][0]["finish_reason"] = terminal;
            assert!(exchange(Wire::OpenAi, v).await.is_err());
        }
    }

    #[tokio::test]
    async fn parity_http_rejects_tools_refusals_and_reasoning_only() {
        for field in ["tool_calls", "function_call", "refusal", "reasoning_only"] {
            let mut v = answer();
            match field {
                "tool_calls" => v["choices"][0]["message"][field] = json!([{"type":"function"}]),
                "reasoning_only" => {
                    v["choices"][0]["message"]["content"] = json!(null);
                    v["choices"][0]["message"]["reasoning"] = json!("final answer");
                }
                _ => v["choices"][0]["message"][field] = json!("present"),
            }
            assert!(exchange(Wire::OpenAi, v).await.is_err(), "accepted {field}");
        }
    }

    #[tokio::test]
    async fn parity_http_requires_authoritative_anthropic_and_ollama_completion() {
        let anthropic = json!({"model":"observed-model","type":"message","role":"assistant","stop_reason":"end_turn","content":[{"type":"text","text":"answer"}]});
        assert!(exchange(Wire::Anthropic, anthropic.clone()).await.is_ok());
        for reason in [json!("max_tokens"), json!(null), json!("tool_use")] {
            let mut v = anthropic.clone();
            v["stop_reason"] = reason;
            assert!(exchange(Wire::Anthropic, v).await.is_err());
        }
        let ollama = json!({"model":"observed-model","done":true,"done_reason":"stop","message":{"role":"assistant","content":"answer"}});
        assert!(exchange(Wire::Ollama, ollama.clone()).await.is_ok());
        for reason in [json!("length"), json!(null)] {
            let mut v = ollama.clone();
            v["done_reason"] = reason;
            assert!(exchange(Wire::Ollama, v).await.is_err());
        }
    }

    #[tokio::test]
    async fn parity_http_does_not_retry_http_failure() {
        let (url, task) = server(429, json!({"error":"fixture"}));
        let result = complete(Wire::OpenAi, &url, "fixture", "model", "prompt").await;
        assert!(result.is_err());
        assert_eq!(task.join().unwrap(), 1);
    }

    #[tokio::test]
    async fn parity_http_refuses_oversized_input_before_network() {
        assert!(complete(
            Wire::OpenAi,
            "http://127.0.0.1:1",
            "fixture",
            "model",
            &"x".repeat(65537)
        )
        .await
        .is_err());
    }
}
