use std::sync::{Arc, Mutex};

use hsm_agent_core::{
    AgentError, AgentEventKind, EventSink, Prompt, TurnCancellation, TurnExecutor,
};
use hsm_agent_runtime::{RuntimeSession, RuntimeSurface, RuntimeTerminal};
use serde_json::json;
use tokio::sync::Notify;

struct Scripted {
    result: Result<&'static str, &'static str>,
}

impl TurnExecutor for Scripted {
    async fn execute(
        &mut self,
        _prompt: Prompt,
        events: &EventSink,
        _cancellation: TurnCancellation,
    ) -> Result<String, AgentError> {
        events
            .emit(AgentEventKind::ToolCall, json!({ "call_id": "c1" }))
            .unwrap();
        events
            .emit(AgentEventKind::ToolResult, json!({ "call_id": "c1" }))
            .unwrap();
        self.result
            .map(str::to_owned)
            .map_err(|error| AgentError::Turn(error.into()))
    }
}

#[tokio::test]
async fn every_surface_observes_the_same_tool_and_terminal_contract() {
    for surface in [
        RuntimeSurface::Console,
        RuntimeSurface::HeadlessCli,
        RuntimeSurface::Eval,
        RuntimeSurface::MetaHarness,
        RuntimeSurface::NativeWorker,
        RuntimeSurface::ExternalWorker,
        RuntimeSurface::ProtocolAdapter,
    ] {
        let mut runtime = RuntimeSession::new(
            surface,
            format!("surface-{surface:?}"),
            Scripted { result: Ok("done") },
        )
        .unwrap();
        let kinds = Arc::new(Mutex::new(Vec::new()));
        let observed = Arc::clone(&kinds);
        let terminal = runtime
            .run_turn("work", move |event| {
                observed.lock().unwrap().push(event.kind);
                Ok(())
            })
            .await
            .unwrap();
        assert!(terminal.is_success());
        assert_eq!(
            *kinds.lock().unwrap(),
            [
                AgentEventKind::RunStarted,
                AgentEventKind::ToolCall,
                AgentEventKind::ToolResult,
                AgentEventKind::RunCompleted,
            ]
        );
    }
}

#[tokio::test]
async fn pending_handoff_is_failure_not_success() {
    let mut runtime = RuntimeSession::new(
        RuntimeSurface::ExternalWorker,
        "pending",
        Scripted {
            result: Err("pending handoff"),
        },
    )
    .unwrap();
    let terminal = runtime.run_turn("work", |_| Ok(())).await.unwrap();
    assert!(matches!(
        terminal,
        RuntimeTerminal::Failed(AgentError::Turn(message)) if message == "pending handoff"
    ));
}

#[tokio::test]
async fn observer_failure_cancels_and_drains_before_session_reuse() {
    let mut runtime = RuntimeSession::new(
        RuntimeSurface::HeadlessCli,
        "observer-failure",
        Scripted { result: Ok("done") },
    )
    .unwrap();
    let error = runtime
        .run_turn("first", |_| anyhow::bail!("writer closed"))
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        hsm_agent_runtime::RuntimeError::Observer(_)
    ));

    let kinds = Arc::new(Mutex::new(Vec::new()));
    let observed = Arc::clone(&kinds);
    let terminal = runtime
        .run_turn("second", move |event| {
            observed.lock().unwrap().push(event.kind);
            Ok(())
        })
        .await
        .unwrap();
    assert!(terminal.is_success());
    assert_eq!(
        kinds.lock().unwrap().first(),
        Some(&AgentEventKind::RunStarted)
    );
    assert_eq!(
        kinds.lock().unwrap().last(),
        Some(&AgentEventKind::RunCompleted)
    );
}

struct Blocking(Arc<Notify>);

impl TurnExecutor for Blocking {
    async fn execute(
        &mut self,
        _prompt: Prompt,
        _events: &EventSink,
        cancellation: TurnCancellation,
    ) -> Result<String, AgentError> {
        self.0.notify_one();
        cancellation.cancelled().await;
        Err(AgentError::Cancelled)
    }
}

#[tokio::test]
async fn cancellation_still_observes_one_failed_terminal() {
    let started = Arc::new(Notify::new());
    let mut runtime = RuntimeSession::new(
        RuntimeSurface::Console,
        "cancel",
        Blocking(Arc::clone(&started)),
    )
    .unwrap();
    let cancel = async move { started.notified().await };
    let kinds = Arc::new(Mutex::new(Vec::new()));
    let observed = Arc::clone(&kinds);
    let terminal = runtime
        .run_turn_with_cancel(
            "work",
            move |event| {
                observed.lock().unwrap().push(event.kind);
                Ok(())
            },
            cancel,
        )
        .await
        .unwrap();
    assert!(matches!(
        terminal,
        RuntimeTerminal::Failed(AgentError::Cancelled)
    ));
    assert_eq!(
        kinds
            .lock()
            .unwrap()
            .iter()
            .filter(|kind| kind.is_terminal())
            .count(),
        1
    );
}
