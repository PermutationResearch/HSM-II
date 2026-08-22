//! Shared-runtime adapter for Company OS native worker turns.
//!
//! Company OS retains admission, tenancy, tool authority, receipts, and
//! settlement. This module only projects one already-admitted agent turn into
//! the canonical runtime lifecycle and event grammar.

use std::collections::HashSet;
use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use hsm_agent_core::{
    AgentError, AgentEvent, AgentEventKind, EventSink, Prompt, TurnCancellation, TurnExecutor,
};
use hsm_agent_runtime::{RuntimeSession, RuntimeSurface, RuntimeTerminal};
use serde_json::json;

use crate::company_os::research_workflow::CancellationToken as ResearchCancellationToken;
use crate::personal::gateway::Message;
use crate::personal::EnhancedPersonalAgent;
use crate::runtime_control::{self, CompletionEvent};
use crate::tools::company_os_tools::{with_company_research_cancellation, with_company_tool_scope};

trait NativeTurnHandler: Send + 'static {
    fn handle(
        &mut self,
        message: Message,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<String>> + Send + '_>>;
}

impl NativeTurnHandler for EnhancedPersonalAgent {
    fn handle(
        &mut self,
        message: Message,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<String>> + Send + '_>> {
        Box::pin(self.handle_message(message))
    }
}

struct NativeWorkerTurnExecutor<H> {
    handler: H,
    message: Message,
    correlation_key: String,
    company_id: String,
    task_id: String,
}

struct LocalReplyExecutor {
    reply: String,
}

struct ManagedModelTurnExecutor<F> {
    operation: Option<F>,
}

impl<F> TurnExecutor for ManagedModelTurnExecutor<F>
where
    F: Future<Output = anyhow::Result<String>> + Send + 'static,
{
    async fn execute(
        &mut self,
        _prompt: Prompt,
        events: &EventSink,
        cancellation: TurnCancellation,
    ) -> Result<String, AgentError> {
        if cancellation.is_cancelled() {
            return Err(AgentError::Cancelled);
        }
        let operation = self
            .operation
            .take()
            .ok_or_else(|| AgentError::Turn("managed model turn cannot be replayed".into()))?;
        let reply = operation
            .await
            .map_err(|error| AgentError::Turn(error.to_string()))?;
        if cancellation.is_cancelled() {
            return Err(AgentError::Cancelled);
        }
        events
            .emit(
                AgentEventKind::AssistantMessage,
                json!({ "content": reply }),
            )
            .map_err(|error| AgentError::Turn(error.to_string()))?;
        Ok(reply)
    }
}

impl TurnExecutor for LocalReplyExecutor {
    async fn execute(
        &mut self,
        _prompt: Prompt,
        events: &EventSink,
        cancellation: TurnCancellation,
    ) -> Result<String, AgentError> {
        if cancellation.is_cancelled() {
            return Err(AgentError::Cancelled);
        }
        events
            .emit(
                AgentEventKind::AssistantMessage,
                json!({ "content": self.reply }),
            )
            .map_err(|error| AgentError::Turn(error.to_string()))?;
        Ok(self.reply.clone())
    }
}

impl<H: NativeTurnHandler> TurnExecutor for NativeWorkerTurnExecutor<H> {
    fn cancellation_drain_timeout(&self) -> Duration {
        // Research DAGs observe a task-local token. Keep polling the handler
        // briefly after turn cancellation so the DAG can produce its typed
        // cancelled report and release dependency-ready work cooperatively.
        Duration::from_secs(1)
    }

    async fn execute(
        &mut self,
        prompt: Prompt,
        events: &EventSink,
        cancellation: TurnCancellation,
    ) -> Result<String, AgentError> {
        let mut completions = runtime_control::subscribe_completions();
        let mut message = self.message.clone();
        message.content = prompt.instruction;
        let correlation_key = self.correlation_key.clone();
        let company_id = self.company_id.clone();
        let task_id = self.task_id.clone();
        let mut seen_tool_calls = HashSet::new();
        let research_cancellation = ResearchCancellationToken::new();
        let handled = with_company_tool_scope(
            company_id,
            task_id,
            with_company_research_cancellation(
                research_cancellation.clone(),
                runtime_control::with_completion_task_key(
                    correlation_key.clone(),
                    self.handler.handle(message),
                ),
            ),
        );
        tokio::pin!(handled);
        let mut cancellation_observed = false;

        loop {
            tokio::select! {
                biased;
                () = cancellation.cancelled(), if !cancellation_observed => {
                    cancellation_observed = true;
                    research_cancellation.cancel();
                },
                received = completions.recv() => match received {
                    Ok(event) => bridge_completion_event(
                        event,
                        &correlation_key,
                        events,
                        &mut seen_tool_calls,
                    )?,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        return Err(AgentError::Turn(
                            "native runtime completion bridge closed before turn completion".into(),
                        ));
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                        return Err(AgentError::Turn(format!(
                            "native runtime completion bridge lagged by {skipped} event(s)"
                        )));
                    }
                },
                result = &mut handled => {
                    drain_completion_events(
                        &mut completions,
                        &correlation_key,
                        events,
                        &mut seen_tool_calls,
                    )?;
                    if cancellation_observed {
                        return Err(AgentError::Cancelled);
                    }
                    return match result {
                        Ok(reply) => {
                            events
                                .emit(
                                    AgentEventKind::AssistantMessage,
                                    json!({ "content": reply }),
                                )
                                .map_err(|error| AgentError::Turn(error.to_string()))?;
                            Ok(reply)
                        }
                        Err(error) => Err(AgentError::Turn(error.to_string())),
                    };
                }
            }
        }
    }
}

fn drain_completion_events(
    completions: &mut tokio::sync::broadcast::Receiver<CompletionEvent>,
    correlation_key: &str,
    events: &EventSink,
    seen_tool_calls: &mut HashSet<String>,
) -> Result<(), AgentError> {
    loop {
        match completions.try_recv() {
            Ok(event) => {
                bridge_completion_event(event, correlation_key, events, seen_tool_calls)?;
            }
            Err(tokio::sync::broadcast::error::TryRecvError::Empty) => return Ok(()),
            Err(tokio::sync::broadcast::error::TryRecvError::Closed) => {
                return Err(AgentError::Turn(
                    "native runtime completion bridge closed before terminal drain".into(),
                ));
            }
            Err(tokio::sync::broadcast::error::TryRecvError::Lagged(skipped)) => {
                return Err(AgentError::Turn(format!(
                    "native runtime completion bridge lagged by {skipped} event(s)"
                )));
            }
        }
    }
}

fn bridge_completion_event(
    event: CompletionEvent,
    correlation_key: &str,
    events: &EventSink,
    seen_tool_calls: &mut HashSet<String>,
) -> Result<(), AgentError> {
    if event.task_key.as_deref() != Some(correlation_key) {
        return Ok(());
    }
    match event.event_type.as_str() {
        "tool_start" => {
            let call_id = required_field(event.call_id.as_deref(), "call_id", &event.event_type)?;
            let tool_name =
                required_field(event.tool_name.as_deref(), "tool_name", &event.event_type)?;
            if seen_tool_calls.insert(call_id.to_string()) {
                events
                    .emit(
                        AgentEventKind::ToolCall,
                        json!({
                            "call_id": call_id,
                            "tool_name": tool_name,
                            "input": event.input,
                        }),
                    )
                    .map_err(|error| AgentError::Turn(error.to_string()))?;
            }
        }
        // Input deltas are cumulative UI previews. The authoritative
        // `tool_start` event follows with redacted complete parameters.
        "tool_start_delta" => {}
        "tool_complete" | "tool_error" => {
            let call_id = required_field(event.call_id.as_deref(), "call_id", &event.event_type)?;
            let tool_name =
                required_field(event.tool_name.as_deref(), "tool_name", &event.event_type)?;
            if !seen_tool_calls.contains(call_id) {
                return Err(AgentError::Turn(format!(
                    "native runtime received {} for unseen tool call {call_id}",
                    event.event_type
                )));
            }
            events
                .emit(
                    AgentEventKind::ToolResult,
                    json!({
                        "call_id": call_id,
                        "tool_name": tool_name,
                        "success": event.success,
                        "message": event.message,
                        "output_len": event.output_len,
                    }),
                )
                .map_err(|error| AgentError::Turn(error.to_string()))?;
        }
        _ => {}
    }
    Ok(())
}

fn required_field<'a>(
    value: Option<&'a str>,
    field: &str,
    event_type: &str,
) -> Result<&'a str, AgentError> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            AgentError::Turn(format!(
                "native runtime correlated {event_type} event is missing {field}"
            ))
        })
}

#[derive(Debug)]
pub enum NativeRuntimeTurnError {
    TimedOut(u64),
    Turn(String),
    Runtime(String),
}

impl std::fmt::Display for NativeRuntimeTurnError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TimedOut(seconds) => {
                write!(formatter, "native runtime turn timed out after {seconds}s")
            }
            Self::Turn(error) => write!(formatter, "native runtime turn failed: {error}"),
            Self::Runtime(error) => write!(formatter, "native runtime contract failed: {error}"),
        }
    }
}

impl std::error::Error for NativeRuntimeTurnError {}

pub(crate) struct NativeRuntimeTurnContext {
    surface: RuntimeSurface,
    session_id: String,
    correlation_key: String,
    company_id: String,
    task_id: String,
    timeout: Duration,
}

impl NativeRuntimeTurnContext {
    pub(crate) fn new(
        surface: RuntimeSurface,
        session_id: impl Into<String>,
        correlation_key: impl Into<String>,
        company_id: impl Into<String>,
        task_id: impl Into<String>,
        timeout: Duration,
    ) -> Self {
        Self {
            surface,
            session_id: session_id.into(),
            correlation_key: correlation_key.into(),
            company_id: company_id.into(),
            task_id: task_id.into(),
            timeout,
        }
    }
}

pub(crate) async fn run_native_worker_turn(
    mut agent: EnhancedPersonalAgent,
    context: NativeRuntimeTurnContext,
    message: Message,
) -> Result<String, NativeRuntimeTurnError> {
    // The HTTP worker applies the binding explicitly before constructing the
    // turn, but keep the adapter itself fail-closed for any other native
    // caller that enters an admitted host-model scope.  This prevents a
    // future composition path from recording a bound event while the legacy
    // agent still uses its ambient model.
    if let Some(binding) = crate::company_os::model_gateway::active_host_model_binding() {
        agent
            .bind_host_model(binding)
            .map_err(|error| NativeRuntimeTurnError::Turn(error.to_string()))?;
    }
    run_native_worker_turn_with(agent, context, message, |_| Ok(())).await
}

pub(crate) async fn run_local_reply(
    surface: RuntimeSurface,
    session_id: &str,
    prompt: &str,
    reply: String,
) -> Result<String, NativeRuntimeTurnError> {
    let executor = LocalReplyExecutor { reply };
    let mut session = RuntimeSession::new(surface, session_id, executor)
        .map_err(|error| NativeRuntimeTurnError::Runtime(error.to_string()))?;
    match session.run_turn(prompt, |_| Ok(())).await {
        Ok(RuntimeTerminal::Completed(result)) => Ok(result.final_message),
        Ok(RuntimeTerminal::Failed(error)) => Err(NativeRuntimeTurnError::Turn(error.to_string())),
        Err(error) => Err(NativeRuntimeTurnError::Runtime(error.to_string())),
    }
}

/// Execute a model-driving operation inside the canonical RuntimeSession
/// lifecycle. This is the adapter for legacy-shaped utilities whose output is
/// not a Company task turn but must still receive uniform terminal semantics.
pub async fn run_managed_model_turn<F>(
    surface: RuntimeSurface,
    session_id: &str,
    prompt: &str,
    operation: F,
) -> Result<String, NativeRuntimeTurnError>
where
    F: Future<Output = anyhow::Result<String>> + Send + 'static,
{
    let executor = ManagedModelTurnExecutor {
        operation: Some(operation),
    };
    let mut session = RuntimeSession::new(surface, session_id, executor)
        .map_err(|error| NativeRuntimeTurnError::Runtime(error.to_string()))?;
    match session.run_turn(prompt, |_| Ok(())).await {
        Ok(RuntimeTerminal::Completed(result)) => Ok(result.final_message),
        Ok(RuntimeTerminal::Failed(error)) => Err(NativeRuntimeTurnError::Turn(error.to_string())),
        Err(error) => Err(NativeRuntimeTurnError::Runtime(error.to_string())),
    }
}

async fn run_native_worker_turn_with<H: NativeTurnHandler>(
    handler: H,
    context: NativeRuntimeTurnContext,
    message: Message,
    observe: impl FnMut(&AgentEvent) -> anyhow::Result<()>,
) -> Result<String, NativeRuntimeTurnError> {
    let NativeRuntimeTurnContext {
        surface,
        session_id,
        correlation_key,
        company_id,
        task_id,
        timeout,
    } = context;
    let prompt = message.content.clone();
    let executor = NativeWorkerTurnExecutor {
        handler,
        message,
        correlation_key,
        company_id,
        task_id,
    };
    let mut session = RuntimeSession::new(surface, &session_id, executor)
        .map_err(|error| NativeRuntimeTurnError::Runtime(error.to_string()))?;
    match session
        .run_turn_with_cancel(prompt, observe, tokio::time::sleep(timeout))
        .await
    {
        Ok(RuntimeTerminal::Completed(result)) => Ok(result.final_message),
        Ok(RuntimeTerminal::Failed(AgentError::Cancelled)) => {
            Err(NativeRuntimeTurnError::TimedOut(timeout.as_secs()))
        }
        Ok(RuntimeTerminal::Failed(error)) => Err(NativeRuntimeTurnError::Turn(error.to_string())),
        Err(error) => Err(NativeRuntimeTurnError::Runtime(error.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::personal::gateway::Platform;
    use chrono::Utc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    struct ScriptedHandler {
        pending: bool,
    }

    struct ResearchCancellationProbeHandler {
        observed: Arc<AtomicBool>,
    }

    impl NativeTurnHandler for ScriptedHandler {
        fn handle(
            &mut self,
            _message: Message,
        ) -> Pin<Box<dyn Future<Output = anyhow::Result<String>> + Send + '_>> {
            let pending = self.pending;
            Box::pin(async move {
                if pending {
                    std::future::pending::<()>().await;
                }
                runtime_control::publish_completion(CompletionEvent {
                    task_key: Some("foreign:generation".to_string()),
                    ..CompletionEvent::tool_start("foreign", "foreign-call", "foreign".into())
                });
                runtime_control::publish_completion(CompletionEvent::tool_start_delta(
                    "read",
                    "call-1",
                    json!({ "partial_json": "{", "done": false }),
                    "tool input preview".into(),
                ));
                runtime_control::publish_completion(CompletionEvent::tool_start_with_input(
                    "read",
                    "call-1",
                    json!({ "path": "README.md" }),
                    "starting read".into(),
                ));
                runtime_control::publish_completion(CompletionEvent::tool_completion_with_output(
                    "read",
                    "call-1",
                    true,
                    "read complete".into(),
                    12,
                ));
                Ok("runtime reply".to_string())
            })
        }
    }

    impl NativeTurnHandler for ResearchCancellationProbeHandler {
        fn handle(
            &mut self,
            _message: Message,
        ) -> Pin<Box<dyn Future<Output = anyhow::Result<String>> + Send + '_>> {
            let observed = self.observed.clone();
            Box::pin(async move {
                let cancellation = crate::tools::company_os_tools::research_cancellation_for_test()
                    .expect("adapter must bind the research cancellation scope");
                cancellation.cancelled().await;
                observed.store(true, Ordering::Release);
                std::future::pending::<()>().await;
                unreachable!()
            })
        }
    }

    fn message(content: &str) -> Message {
        Message {
            id: "message-1".into(),
            platform: Platform::Web,
            channel_id: "company-os".into(),
            channel_name: Some("company-os".into()),
            user_id: "operator".into(),
            user_name: "operator".into(),
            content: content.into(),
            timestamp: Utc::now(),
            attachments: Vec::new(),
            reply_to: None,
            thread_workspace_root: None,
        }
    }

    fn context(
        surface: RuntimeSurface,
        correlation_key: &str,
        timeout: Duration,
    ) -> NativeRuntimeTurnContext {
        NativeRuntimeTurnContext::new(
            surface,
            "native-session",
            correlation_key,
            "company-1",
            "task-1",
            timeout,
        )
    }

    #[tokio::test]
    async fn correlated_tool_events_precede_one_success_terminal() {
        let mut kinds = Vec::new();
        let reply = run_native_worker_turn_with(
            ScriptedHandler { pending: false },
            context(
                RuntimeSurface::Console,
                "success-run:generation",
                Duration::from_secs(1),
            ),
            message("do work"),
            |event| {
                kinds.push(event.kind);
                Ok(())
            },
        )
        .await
        .unwrap();

        assert_eq!(reply, "runtime reply");
        assert_eq!(
            kinds,
            [
                AgentEventKind::RunStarted,
                AgentEventKind::ToolCall,
                AgentEventKind::ToolResult,
                AgentEventKind::AssistantMessage,
                AgentEventKind::RunCompleted,
            ]
        );
        assert_eq!(kinds.iter().filter(|kind| kind.is_terminal()).count(), 1);
    }

    #[tokio::test]
    async fn timeout_cancels_and_drains_one_failure_terminal() {
        let mut kinds = Vec::new();
        let result = run_native_worker_turn_with(
            ScriptedHandler { pending: true },
            context(
                RuntimeSurface::NativeWorker,
                "timeout-run:generation",
                Duration::from_millis(1),
            ),
            message("do work"),
            |event| {
                kinds.push(event.kind);
                Ok(())
            },
        )
        .await;

        assert!(matches!(result, Err(NativeRuntimeTurnError::TimedOut(0))));
        assert_eq!(
            kinds,
            [
                AgentEventKind::RunStarted,
                AgentEventKind::RunError,
                AgentEventKind::RunFailed,
            ]
        );
        assert_eq!(kinds.iter().filter(|kind| kind.is_terminal()).count(), 1);
    }

    #[tokio::test]
    async fn timeout_propagates_to_scoped_research_cancellation() {
        let observed = Arc::new(AtomicBool::new(false));
        let result = run_native_worker_turn_with(
            ResearchCancellationProbeHandler {
                observed: observed.clone(),
            },
            context(
                RuntimeSurface::NativeWorker,
                "research-timeout:generation",
                Duration::from_millis(10),
            ),
            message("research"),
            |_| Ok(()),
        )
        .await;

        assert!(matches!(result, Err(NativeRuntimeTurnError::TimedOut(0))));
        let propagated = tokio::time::timeout(Duration::from_millis(50), async {
            while !observed.load(Ordering::Acquire) {
                tokio::task::yield_now().await;
            }
        })
        .await;
        assert!(
            propagated.is_ok(),
            "turn timeout did not reach the scoped research cancellation token"
        );
    }

    #[tokio::test]
    async fn local_reply_uses_the_same_lifecycle_contract() {
        let executor = LocalReplyExecutor {
            reply: "local answer".into(),
        };
        let mut session =
            RuntimeSession::new(RuntimeSurface::Console, "local-session", executor).unwrap();
        let mut kinds = Vec::new();
        let terminal = session
            .run_turn("local question", |event| {
                kinds.push(event.kind);
                Ok(())
            })
            .await
            .unwrap();

        assert!(matches!(terminal, RuntimeTerminal::Completed(_)));
        assert_eq!(
            kinds,
            [
                AgentEventKind::RunStarted,
                AgentEventKind::AssistantMessage,
                AgentEventKind::RunCompleted,
            ]
        );
    }

    #[test]
    fn console_and_native_entrypoints_cannot_bypass_the_runtime_adapter() {
        let worker_source = include_str!("http_worker.rs");
        assert!(worker_source.contains("run_native_worker_turn("));
        assert!(!worker_source.contains("agent.handle_message(msg)"));

        let native_source = include_str!("native_api.rs");
        assert!(native_source.contains("RuntimeSurface::NativeWorker"));
        assert!(native_source.contains("execute_worker_inner_for_surface("));
    }
}
