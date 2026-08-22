//! Eval/provider binding for the shared agent runtime.
//!
//! Eval policy still owns message construction, memory injection, scoring, and
//! candidate search. The actual provider boundary executes as a kernel turn so
//! eval and meta-harness calls share lifecycle, cancellation, model evidence,
//! and terminal semantics with other supported surfaces.

use std::sync::{Arc, Mutex};

use hsm_agent_core::{
    AgentError, AgentEventKind, EventSink, Prompt, TurnCancellation, TurnExecutor,
};
use hsm_agent_runtime::{RuntimeSession, RuntimeSurface, RuntimeTerminal};
use serde_json::json;

use crate::llm::client::{LlmClient, LlmRequest, LlmResponse};

#[derive(Debug)]
pub(super) struct EvalRuntimeCall {
    pub response: String,
    pub prompt_tokens: usize,
    pub completion_tokens: usize,
    pub error: Option<String>,
    // Retained so the real-provider conformance test can assert the exact
    // kernel lifecycle without exposing runtime events to eval policy.
    #[cfg_attr(not(test), allow(dead_code))]
    pub event_kinds: Vec<AgentEventKind>,
}

#[derive(Default)]
struct Exchange {
    request: Mutex<Option<LlmRequest>>,
    response: Mutex<Option<LlmResponse>>,
}

struct EvalTurnExecutor {
    client: LlmClient,
    exchange: Arc<Exchange>,
    surface: RuntimeSurface,
}

impl TurnExecutor for EvalTurnExecutor {
    async fn execute(
        &mut self,
        prompt: Prompt,
        events: &EventSink,
        cancellation: TurnCancellation,
    ) -> Result<String, AgentError> {
        let request = self
            .exchange
            .request
            .lock()
            .map_err(|_| AgentError::Turn("eval runtime request lock poisoned".into()))?
            .take()
            .ok_or_else(|| AgentError::Turn("eval runtime received no queued request".into()))?;
        let last_user = request
            .messages
            .iter()
            .rev()
            .find(|message| message.role == "user")
            .map(|message| message.content.as_str());
        if last_user != Some(prompt.instruction.as_str()) {
            return Err(AgentError::Turn(
                "eval runtime prompt does not match the queued provider request".into(),
            ));
        }

        let input_messages = request.messages.clone();
        drop(events.emit(
            AgentEventKind::ModelCallStarted,
            json!({
                "surface": self.surface,
                "model": request.model,
                "input": {"messages": input_messages, "tools": []}
            }),
        ));
        let response = tokio::select! {
            biased;
            () = cancellation.cancelled() => {
                drop(events.emit(
                    AgentEventKind::ModelCallFailed,
                    json!({ "surface": self.surface, "cancelled": true }),
                ));
                return Err(AgentError::Cancelled);
            }
            response = self.client.chat(request) => response,
        };
        match response {
            Ok(response) => {
                let content = response.content.clone();
                drop(events.emit(
                    AgentEventKind::ModelCallCompleted,
                    json!({
                        "surface": self.surface,
                        "model": response.model,
                        "prompt_tokens": response.usage.prompt_tokens,
                        "completion_tokens": response.usage.completion_tokens,
                    }),
                ));
                *self.exchange.response.lock().map_err(|_| {
                    AgentError::Turn("eval runtime response lock poisoned".into())
                })? = Some(response);
                Ok(content)
            }
            Err(error) => {
                drop(events.emit(
                    AgentEventKind::ModelCallFailed,
                    json!({ "surface": self.surface, "error": error.to_string() }),
                ));
                Err(AgentError::Turn(error.to_string()))
            }
        }
    }
}

pub(super) struct EvalRuntime {
    client: Option<LlmClient>,
    surface: RuntimeSurface,
    session_id: String,
    exchange: Option<Arc<Exchange>>,
    session: Option<RuntimeSession>,
}

impl EvalRuntime {
    pub fn new(client: LlmClient, surface: RuntimeSurface, session_id: impl AsRef<str>) -> Self {
        Self {
            client: Some(client),
            surface,
            session_id: session_id.as_ref().to_string(),
            exchange: None,
            session: None,
        }
    }

    fn ensure_session(&mut self) -> anyhow::Result<()> {
        if self.session.is_some() {
            return Ok(());
        }
        let exchange = Arc::new(Exchange::default());
        let executor = EvalTurnExecutor {
            client: self
                .client
                .take()
                .ok_or_else(|| anyhow::anyhow!("eval runtime client is unavailable"))?,
            exchange: Arc::clone(&exchange),
            surface: self.surface,
        };
        let session = RuntimeSession::new(self.surface, &self.session_id, executor)?;
        self.exchange = Some(exchange);
        self.session = Some(session);
        Ok(())
    }

    pub async fn call(&mut self, request: LlmRequest) -> EvalRuntimeCall {
        if let Err(error) = self.ensure_session() {
            return failed(&error.to_string());
        }
        let exchange = self.exchange.as_ref().expect("initialized exchange");
        let prompt = request
            .messages
            .iter()
            .rev()
            .find(|message| message.role == "user")
            .map(|message| message.content.clone());
        let Some(prompt) = prompt else {
            return failed("eval provider request has no user prompt");
        };
        {
            let Ok(mut queued) = exchange.request.lock() else {
                return failed("eval runtime request lock poisoned");
            };
            if queued.is_some() {
                return failed("eval runtime already has a queued provider request");
            }
            *queued = Some(request);
        }

        let mut event_kinds = Vec::new();
        let terminal = self
            .session
            .as_mut()
            .expect("initialized session")
            .run_turn(prompt, |event| {
                event_kinds.push(event.kind);
                Ok(())
            })
            .await;
        match terminal {
            Ok(RuntimeTerminal::Completed(result)) => {
                let response = exchange
                    .response
                    .lock()
                    .ok()
                    .and_then(|mut slot| slot.take());
                let Some(response) = response else {
                    return failed_with_events(
                        "eval runtime completed without provider response metadata",
                        event_kinds,
                    );
                };
                if response.content != result.final_message {
                    return failed_with_events(
                        "eval runtime result disagreed with provider response",
                        event_kinds,
                    );
                }
                EvalRuntimeCall {
                    response: response.content,
                    prompt_tokens: response.usage.prompt_tokens,
                    completion_tokens: response.usage.completion_tokens,
                    error: None,
                    event_kinds,
                }
            }
            Ok(RuntimeTerminal::Failed(error)) => {
                failed_with_events(&error.to_string(), event_kinds)
            }
            Err(error) => failed_with_events(&error.to_string(), event_kinds),
        }
    }
}

fn failed(message: &str) -> EvalRuntimeCall {
    failed_with_events(message, Vec::new())
}

fn failed_with_events(message: &str, event_kinds: Vec<AgentEventKind>) -> EvalRuntimeCall {
    EvalRuntimeCall {
        response: format!("[ERROR: {message}]"),
        prompt_tokens: 0,
        completion_tokens: 0,
        error: Some(message.to_string()),
        event_kinds,
    }
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use axum::{routing::post, Json, Router};
    use serde_json::json;
    use tokio::net::TcpListener;

    use super::*;
    use crate::llm::client::Message;

    #[tokio::test]
    async fn real_provider_call_uses_kernel_lifecycle_and_preserves_usage() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(
                listener,
                Router::new().route(
                    "/v1/chat/completions",
                    post(|| async {
                        Json(json!({
                            "choices": [{"message": {"role": "assistant", "content": "runtime answer"}}],
                            "usage": {"prompt_tokens": 4, "completion_tokens": 3, "total_tokens": 7}
                        }))
                    }),
                ),
            )
            .await
            .unwrap();
        });
        let client = LlmClient::openai_compatible_for_test(format!("http://{address}/v1"));
        let mut runtime = EvalRuntime::new(client, RuntimeSurface::Eval, "eval-test");
        let call = runtime
            .call(LlmRequest {
                model: "test-model".into(),
                messages: vec![Message::user("question")],
                ..LlmRequest::default()
            })
            .await;
        server.abort();

        assert_eq!(call.response, "runtime answer");
        assert_eq!((call.prompt_tokens, call.completion_tokens), (4, 3));
        assert_eq!(call.error, None);
        assert_eq!(
            call.event_kinds,
            [
                AgentEventKind::RunStarted,
                AgentEventKind::ModelCallStarted,
                AgentEventKind::ModelCallCompleted,
                AgentEventKind::RunCompleted,
            ]
        );
        assert_eq!(
            call.event_kinds
                .iter()
                .filter(|kind| kind.is_terminal())
                .count(),
            1
        );
    }

    #[tokio::test]
    async fn provider_rejection_is_one_kernel_failure_terminal() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(
                listener,
                Router::new().route(
                    "/v1/chat/completions",
                    post(|| async {
                        (
                            StatusCode::UNAUTHORIZED,
                            Json(json!({ "error": "provider denied request" })),
                        )
                    }),
                ),
            )
            .await
            .unwrap();
        });
        let client = LlmClient::openai_compatible_for_test(format!("http://{address}/v1"));
        let mut runtime = EvalRuntime::new(client, RuntimeSurface::MetaHarness, "meta-test");
        let call = runtime
            .call(LlmRequest {
                model: "test-model".into(),
                messages: vec![Message::user("question")],
                ..LlmRequest::default()
            })
            .await;
        server.abort();

        assert_eq!((call.prompt_tokens, call.completion_tokens), (0, 0));
        assert!(call.error.is_some());
        assert!(call.response.starts_with("[ERROR: "));
        assert_eq!(
            call.event_kinds,
            [
                AgentEventKind::RunStarted,
                AgentEventKind::ModelCallStarted,
                AgentEventKind::ModelCallFailed,
                AgentEventKind::RunError,
                AgentEventKind::RunFailed,
            ]
        );
        assert_eq!(
            call.event_kinds
                .iter()
                .filter(|kind| kind.is_terminal())
                .count(),
            1
        );
    }
}
