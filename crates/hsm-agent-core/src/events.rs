//! Typed, ordered agent event stream.
//!
//! ## Provenance (Apache-2.0 §4)
//!
//! Derived from nanocodex `crates/nanocodex-core/src/events.rs`, pinned at
//! commit `81386c9885c96c91fba235d634e391b198e660f1`
//! (<https://github.com/gakonst/nanocodex>, `MIT OR Apache-2.0`,
//! Copyright (c) 2026 Nanocodex Contributors). Vendored reference source lives
//! at `third_party/nanocodex/`; see its `PROVENANCE.md`.
//!
//! **Modifications from upstream:**
//! - `EventSink` is public (not `#[doc(hidden)]`): Company OS embedders emit
//!   events from their own turn executors, so the sink is API, not plumbing.
//! - Event kinds covering upstream's WebSocket warmup/connection lifecycle are
//!   omitted. Of upstream's transport kinds, only the four the Phase 2
//!   transport crate actually emits are ported (`model.call.*`,
//!   `model.attempt.retrying`); the rest stay out until something emits them.
//! - JSONL writer helpers are omitted until an embedder needs them.
//!
//! Ordering and drop semantics are ported unchanged: events carry a
//! monotonically increasing `seq` per session, and dropping the [`AgentEvents`]
//! receiver makes event production a silent no-op rather than an error.

use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc,
};

use serde::{Deserialize, Serialize};
use serde_json::value::{to_raw_value, RawValue};
use tokio::sync::mpsc;

/// Version stamped on every event so persisted streams stay decodable.
const PROTOCOL_VERSION: u32 = 1;

#[derive(Debug, thiserror::Error)]
pub enum EventError {
    #[error("failed to encode agent event")]
    Encode(#[source] serde_json::Error),
    #[error("{0:?} is owned by the agent driver and cannot be emitted by an executor")]
    ReservedLifecycle(AgentEventKind),
}

/// One ordered event emitted by an agent run.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct AgentEvent {
    pub protocol_version: u32,
    /// Session identifier shared by every event of one agent.
    pub session_id: Arc<str>,
    /// Monotonically increasing per-session sequence number, starting at 1.
    pub seq: u64,
    #[serde(rename = "type")]
    pub kind: AgentEventKind,
    pub payload: Box<RawValue>,
}

impl AgentEvent {
    /// Decodes the event payload into a caller-selected typed shape.
    ///
    /// # Errors
    ///
    /// Returns an error when the retained payload does not match `T`.
    pub fn decode_payload<T: serde::de::DeserializeOwned>(&self) -> Result<T, serde_json::Error> {
        serde_json::from_str(self.payload.get())
    }
}

/// Stable event categories emitted by the agent runtime.
///
/// Serialized names are wire contract: renaming one breaks every persisted
/// stream and external consumer, so additions are cheap but renames are not.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum AgentEventKind {
    #[serde(rename = "run.started")]
    RunStarted,
    #[serde(rename = "run.completed")]
    RunCompleted,
    #[serde(rename = "run.failed")]
    RunFailed,
    #[serde(rename = "run.error")]
    RunError,
    #[serde(rename = "assistant.delta")]
    AssistantDelta,
    #[serde(rename = "assistant.message")]
    AssistantMessage,
    #[serde(rename = "reasoning.summary.delta")]
    ReasoningSummaryDelta,
    #[serde(rename = "tool.call")]
    ToolCall,
    #[serde(rename = "tool.result")]
    ToolResult,
    #[serde(rename = "model.call.started")]
    ModelCallStarted,
    #[serde(rename = "model.call.completed")]
    ModelCallCompleted,
    #[serde(rename = "model.call.failed")]
    ModelCallFailed,
    /// A deferred-compaction lifecycle event: planned, repaired, installed,
    /// refused, or invalidated. The payload carries the compaction receipt
    /// and validation evidence on install — the ledger's persistence source.
    #[serde(rename = "context.compaction")]
    ContextCompaction,
    #[serde(rename = "model.attempt.retrying")]
    ModelAttemptRetrying,
}

impl AgentEventKind {
    /// Returns whether this event belongs exclusively to the lifecycle driver.
    #[must_use]
    pub const fn is_lifecycle(self) -> bool {
        matches!(
            self,
            Self::RunStarted | Self::RunCompleted | Self::RunFailed | Self::RunError
        )
    }

    /// Returns whether this event completes a turn.
    #[must_use]
    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::RunCompleted | Self::RunFailed)
    }
}

/// The receiving half of an agent's typed event stream.
pub struct AgentEvents {
    receiver: mpsc::UnboundedReceiver<AgentEvent>,
}

impl AgentEvents {
    /// Receives the next event, or `None` after all emitters are dropped.
    pub async fn recv(&mut self) -> Option<AgentEvent> {
        self.receiver.recv().await
    }
}

/// Emission handle held by the driver and by turn executors.
///
/// Cloneable; all clones share one sequence counter, so interleaved emitters
/// still produce a totally ordered stream.
#[derive(Clone)]
pub struct EventSink {
    session_id: Arc<str>,
    next_seq: Arc<AtomicU64>,
    sender: mpsc::UnboundedSender<AgentEvent>,
}

impl EventSink {
    /// Creates a connected sink/stream pair for one agent session.
    #[must_use]
    pub fn channel(session_id: String) -> (Self, AgentEvents) {
        let (sender, receiver) = mpsc::unbounded_channel();
        (
            Self {
                session_id: session_id.into(),
                next_seq: Arc::new(AtomicU64::new(1)),
                sender,
            },
            AgentEvents { receiver },
        )
    }

    #[must_use]
    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    /// Emits an event when a receiver is present and otherwise discards it.
    ///
    /// A dropped receiver is deliberately not an error: an embedder that only
    /// wants turn results must not pay for, or crash on, event production.
    ///
    /// # Errors
    ///
    /// Returns an error when the payload cannot be converted to JSON.
    pub fn emit<P: Serialize>(&self, kind: AgentEventKind, payload: P) -> Result<(), EventError> {
        if kind.is_lifecycle() {
            return Err(EventError::ReservedLifecycle(kind));
        }
        self.emit_inner(kind, payload)
    }

    pub(crate) fn emit_lifecycle<P: Serialize>(
        &self,
        kind: AgentEventKind,
        payload: P,
    ) -> Result<(), EventError> {
        debug_assert!(kind.is_lifecycle());
        self.emit_inner(kind, payload)
    }

    fn emit_inner<P: Serialize>(&self, kind: AgentEventKind, payload: P) -> Result<(), EventError> {
        let payload = to_raw_value(&payload).map_err(EventError::Encode)?;
        let seq = self.next_seq.fetch_add(1, Ordering::Relaxed);
        drop(self.sender.send(AgentEvent {
            protocol_version: PROTOCOL_VERSION,
            session_id: Arc::clone(&self.session_id),
            seq,
            kind,
            payload,
        }));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{AgentEventKind, EventSink};

    #[tokio::test]
    async fn events_are_ordered_and_receiver_drop_is_not_an_error() {
        let (sink, mut events) = EventSink::channel("session-1".to_owned());
        sink.emit_lifecycle(AgentEventKind::RunStarted, json!({ "n": 1 }))
            .unwrap();
        sink.emit_lifecycle(AgentEventKind::RunCompleted, json!({ "n": 2 }))
            .unwrap();
        let first = events.recv().await.unwrap();
        let second = events.recv().await.unwrap();
        assert_eq!((first.seq, first.kind), (1, AgentEventKind::RunStarted));
        assert_eq!((second.seq, second.kind), (2, AgentEventKind::RunCompleted));
        assert_eq!(
            second.decode_payload::<serde_json::Value>().unwrap()["n"],
            2
        );
        drop(events);
        sink.emit_lifecycle(AgentEventKind::RunFailed, json!({}))
            .unwrap();
    }

    #[tokio::test]
    async fn cloned_sinks_share_one_ordered_sequence() {
        let (sink, mut events) = EventSink::channel("session-2".to_owned());
        let clone = sink.clone();
        sink.emit(AgentEventKind::ToolCall, json!({})).unwrap();
        clone.emit(AgentEventKind::ToolResult, json!({})).unwrap();
        sink.emit(AgentEventKind::AssistantMessage, json!({}))
            .unwrap();
        let seqs: Vec<u64> = [
            events.recv().await.unwrap(),
            events.recv().await.unwrap(),
            events.recv().await.unwrap(),
        ]
        .iter()
        .map(|event| event.seq)
        .collect();
        assert_eq!(seqs, vec![1, 2, 3]);
    }

    #[test]
    fn event_kind_wire_names_are_pinned() {
        // These strings are wire contract; a rename must fail a test, not slip
        // through review.
        for (kind, wire) in [
            (AgentEventKind::RunStarted, "\"run.started\""),
            (AgentEventKind::RunCompleted, "\"run.completed\""),
            (AgentEventKind::RunFailed, "\"run.failed\""),
            (AgentEventKind::RunError, "\"run.error\""),
            (AgentEventKind::AssistantDelta, "\"assistant.delta\""),
            (AgentEventKind::AssistantMessage, "\"assistant.message\""),
            (
                AgentEventKind::ReasoningSummaryDelta,
                "\"reasoning.summary.delta\"",
            ),
            (AgentEventKind::ToolCall, "\"tool.call\""),
            (AgentEventKind::ToolResult, "\"tool.result\""),
            (AgentEventKind::ModelCallStarted, "\"model.call.started\""),
            (
                AgentEventKind::ModelCallCompleted,
                "\"model.call.completed\"",
            ),
            (AgentEventKind::ModelCallFailed, "\"model.call.failed\""),
            (
                AgentEventKind::ModelAttemptRetrying,
                "\"model.attempt.retrying\"",
            ),
        ] {
            assert_eq!(serde_json::to_string(&kind).unwrap(), wire);
        }
    }

    #[test]
    fn only_run_completed_and_run_failed_are_terminal() {
        for kind in [
            AgentEventKind::RunStarted,
            AgentEventKind::RunError,
            AgentEventKind::AssistantDelta,
            AgentEventKind::AssistantMessage,
            AgentEventKind::ReasoningSummaryDelta,
            AgentEventKind::ToolCall,
            AgentEventKind::ToolResult,
            AgentEventKind::ModelCallStarted,
            AgentEventKind::ModelCallCompleted,
            AgentEventKind::ModelCallFailed,
            AgentEventKind::ModelAttemptRetrying,
        ] {
            assert!(!kind.is_terminal());
        }
        assert!(AgentEventKind::RunCompleted.is_terminal());
        assert!(AgentEventKind::RunFailed.is_terminal());
    }

    #[test]
    fn executors_cannot_forge_lifecycle_events() {
        let (sink, _events) = EventSink::channel("s".into());
        for kind in [
            AgentEventKind::RunStarted,
            AgentEventKind::RunCompleted,
            AgentEventKind::RunFailed,
            AgentEventKind::RunError,
        ] {
            assert!(matches!(
                sink.emit(kind, json!({})),
                Err(super::EventError::ReservedLifecycle(rejected)) if rejected == kind
            ));
        }
    }
}
