//! End-to-end behavior of the capability-gated transport stack, driven
//! through the real `hsm-agent-core` lifecycle (no mocked layers between the
//! agent handle and the base service).

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    task::{Context, Poll},
};

use hsm_agent_core::{Agent, AgentError, AgentEventKind};
use hsm_agent_transport::{
    ChatResponse, ProviderAttempt, ProviderTurnExecutor, RecoveryCapability, TransportError,
};
use tower::Service;

/// Scripted base provider service: pops one result per call and records what
/// each dispatch actually carried.
#[derive(Clone)]
struct ScriptedProvider {
    script: Arc<Mutex<VecDeque<Result<ChatResponse, TransportError>>>>,
    seen: Arc<Mutex<Vec<(String, u32, usize)>>>,
}

impl ScriptedProvider {
    fn new(script: Vec<Result<ChatResponse, TransportError>>) -> Self {
        Self {
            script: Arc::new(Mutex::new(script.into())),
            seen: Arc::new(Mutex::new(Vec::new())),
        }
    }

    fn seen(&self) -> Vec<(String, u32, usize)> {
        self.seen.lock().unwrap().clone()
    }
}

impl Service<ProviderAttempt> for ScriptedProvider {
    type Response = ChatResponse;
    type Error = TransportError;
    type Future = std::future::Ready<Result<ChatResponse, TransportError>>;

    fn poll_ready(&mut self, _: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, attempt: ProviderAttempt) -> Self::Future {
        self.seen.lock().unwrap().push((
            attempt.idempotency_key.clone(),
            attempt.attempt,
            attempt.messages.len(),
        ));
        let result = self
            .script
            .lock()
            .unwrap()
            .pop_front()
            .expect("scripted provider called more times than scripted");
        std::future::ready(result)
    }
}

fn ok(message: &str) -> Result<ChatResponse, TransportError> {
    Ok(ChatResponse {
        message: message.to_owned(),
        total_tokens: None,
    })
}

#[tokio::test]
async fn pre_dispatch_failures_retry_even_for_reconcile_only() {
    let provider = ScriptedProvider::new(vec![
        Err(TransportError::not_dispatched("connect refused")),
        ok("recovered"),
    ]);
    let executor = ProviderTurnExecutor::new(provider.clone(), RecoveryCapability::ReconcileOnly);
    let (agent, _events) = Agent::new(executor).unwrap();
    let result = agent.prompt("hi").await.unwrap().result().await.unwrap();
    assert_eq!(result.final_message, "recovered");
    let seen = provider.seen();
    assert_eq!(seen.len(), 2);
    // Same idempotency key on both attempts; attempt counter advanced.
    assert_eq!(seen[0].0, seen[1].0);
    assert_eq!((seen[0].1, seen[1].1), (1, 2));
}

#[tokio::test]
async fn ambiguous_failure_fails_closed_for_reconcile_only() {
    let provider = ScriptedProvider::new(vec![Err(TransportError::ambiguous(
        "stream ended without finish marker",
    ))]);
    let executor = ProviderTurnExecutor::new(provider.clone(), RecoveryCapability::ReconcileOnly);
    let (agent, _events) = Agent::new(executor).unwrap();
    let outcome = agent.prompt("hi").await.unwrap().result().await;
    // Typed fail-closed error — NOT a retryable Turn error.
    assert!(matches!(
        outcome,
        Err(AgentError::ReconciliationRequired(_))
    ));
    // Exactly one dispatch: the stack must not have retried behind our back.
    assert_eq!(provider.seen().len(), 1);
}

#[tokio::test]
async fn ambiguous_failure_retries_with_same_key_for_idempotency_capable() {
    let provider = ScriptedProvider::new(vec![
        Err(TransportError::ambiguous("send interrupted")),
        ok("deduplicated"),
    ]);
    let executor = ProviderTurnExecutor::new(
        provider.clone(),
        RecoveryCapability::IdempotencyAndRetrieval,
    );
    let (agent, _events) = Agent::new(executor).unwrap();
    let result = agent.prompt("hi").await.unwrap().result().await.unwrap();
    assert_eq!(result.final_message, "deduplicated");
    let seen = provider.seen();
    assert_eq!(seen.len(), 2);
    // The reused key is what makes this retry safe at all.
    assert_eq!(seen[0].0, seen[1].0);
}

#[tokio::test]
async fn permanent_rejection_is_never_retried() {
    let provider = ScriptedProvider::new(vec![Err(TransportError::provider_rejected(
        "401 invalid api key",
        true,
    ))]);
    let executor = ProviderTurnExecutor::new(
        provider.clone(),
        RecoveryCapability::IdempotencyAndRetrieval,
    );
    let (agent, _events) = Agent::new(executor).unwrap();
    let outcome = agent.prompt("hi").await.unwrap().result().await;
    assert!(matches!(outcome, Err(AgentError::Turn(_))));
    assert_eq!(provider.seen().len(), 1);
}

#[tokio::test]
async fn attempt_budget_is_exhausted_then_surfaced() {
    let provider = ScriptedProvider::new(vec![
        Err(TransportError::provider_rejected("500", false)),
        Err(TransportError::provider_rejected("500", false)),
        Err(TransportError::provider_rejected("500", false)),
    ]);
    let executor = ProviderTurnExecutor::new(provider.clone(), RecoveryCapability::ReconcileOnly)
        .max_attempts(3);
    let (agent, _events) = Agent::new(executor).unwrap();
    let outcome = agent.prompt("hi").await.unwrap().result().await;
    assert!(matches!(outcome, Err(AgentError::Turn(_))));
    assert_eq!(provider.seen().len(), 3);
}

#[tokio::test]
async fn history_accumulates_across_turns_and_skips_failed_turns() {
    let provider = ScriptedProvider::new(vec![
        ok("first answer"),
        Err(TransportError::provider_rejected("401", true)),
        ok("second answer"),
    ]);
    let executor = ProviderTurnExecutor::new(provider.clone(), RecoveryCapability::ReconcileOnly)
        .system_prompt("be brief");
    let (agent, _events) = Agent::new(executor).unwrap();

    let first = agent.prompt("one").await.unwrap().result().await.unwrap();
    assert_eq!(first.final_message, "first answer");
    let failed = agent.prompt("two").await.unwrap().result().await;
    assert!(failed.is_err());
    let third = agent.prompt("three").await.unwrap().result().await.unwrap();
    assert_eq!(third.final_message, "second answer");

    let seen = provider.seen();
    // Turn 1: system + user            = 2 messages.
    // Turn 2: system + 2 history + user = 4 messages.
    // Turn 3: still 4 — the failed turn must leave no history residue.
    assert_eq!(
        seen.iter().map(|(_, _, count)| *count).collect::<Vec<_>>(),
        vec![2, 4, 4]
    );
    // Distinct turns use distinct idempotency keys (session:turn format).
    assert_ne!(seen[0].0, seen[1].0);
    assert_ne!(seen[1].0, seen[2].0);
    assert!(seen[0].0.ends_with(":1"));
    assert!(seen[2].0.ends_with(":3"));
}

#[tokio::test]
async fn retry_and_call_lifecycle_events_are_emitted_in_order() {
    let provider = ScriptedProvider::new(vec![
        Err(TransportError::provider_rejected("503", false)),
        ok("done"),
    ]);
    let executor = ProviderTurnExecutor::new(provider, RecoveryCapability::ReconcileOnly);
    let (agent, mut events) = Agent::new(executor).unwrap();
    agent.prompt("hi").await.unwrap().result().await.unwrap();
    let mut kinds = Vec::new();
    while let Some(event) = events.recv().await {
        let terminal = event.kind.is_terminal();
        kinds.push(event.kind);
        if terminal {
            break;
        }
    }
    assert_eq!(
        kinds,
        vec![
            AgentEventKind::RunStarted,
            AgentEventKind::ModelCallStarted,
            AgentEventKind::ModelAttemptRetrying,
            AgentEventKind::ModelCallCompleted,
            AgentEventKind::RunCompleted,
        ]
    );
}

#[tokio::test]
async fn executor_threads_history_and_reported_tokens_through_context_manager() {
    use hsm_agent_core::{EventSink, Prompt, TurnCancellation, TurnExecutor};
    let provider = ScriptedProvider::new(vec![
        Ok(ChatResponse {
            message: "first".to_owned(),
            total_tokens: Some(1_234),
        }),
        Ok(ChatResponse {
            message: "second".to_owned(),
            total_tokens: None,
        }),
    ]);
    let mut executor =
        ProviderTurnExecutor::new(provider.clone(), RecoveryCapability::ReconcileOnly);
    let (events, _stream) = EventSink::channel("ctx-session".to_owned());

    executor
        .execute(Prompt::from("one"), &events, TurnCancellation::new())
        .await
        .unwrap();
    // Success recorded user+assistant into the managed transcript and the
    // provider-reported total flowed into token accounting.
    assert_eq!(executor.context().items().len(), 2);
    assert_eq!(executor.context().active_context_tokens(), 1_234);

    executor
        .execute(Prompt::from("two"), &events, TurnCancellation::new())
        .await
        .unwrap();
    assert_eq!(executor.context().items().len(), 4);
    // Second call reported nothing: prior total plus estimated local tail.
    assert!(executor.context().active_context_tokens() >= 1_234);
    // The dispatched second call contained the first exchange (history len 3:
    // user one, assistant first, user two — no system prompt configured).
    let seen = provider.seen();
    assert_eq!(seen[1].2, 3);
}
