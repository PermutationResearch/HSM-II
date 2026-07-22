//! HSM dialogue event contract (runtime program Phase B, Task 6).
//!
//! Replaces the older "mutable whole-session blob" assumption with an
//! append-only log of typed, content-addressed events that form a tree. Each
//! event carries a stable identity, an optional parent link (enabling branches),
//! a monotonically assigned sequence, company/thread identity, and a SHA-256
//! hash of its payload.
//!
//! Clean-room note: this contract is defined from HSM requirements. It does not
//! copy any upstream session schema, field ordering, or tree organization.
//!
//! ## Credential safety
//!
//! Provider references NEVER carry a raw API key. The only way to associate a
//! provider with a credential is a [`CredentialRef`] that names a Company OS
//! vault key — the secret itself is unreachable from this type system. A
//! regression test asserts that no serialized event ever contains an `api_key`
//! field.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use uuid::Uuid;

use crate::CompanyId;

/// Identifier for a dialogue thread (a single conversation/work stream).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Ord, PartialOrd, Serialize, Deserialize)]
pub struct ThreadId(pub Uuid);

impl ThreadId {
    pub fn new(id: Uuid) -> Self {
        Self(id)
    }
}

/// Identifier for a single dialogue event.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Ord, PartialOrd, Serialize, Deserialize)]
pub struct DialogueEventId(pub Uuid);

impl DialogueEventId {
    pub fn new(id: Uuid) -> Self {
        Self(id)
    }
}

/// Monotonic per-thread sequence number. Parent events always carry a strictly
/// smaller value than their children.
pub type EventSequence = u64;

/// A reference to a credential held in the Company OS vault. This is the only
/// credential-shaped field allowed on a dialogue event; the secret value is
/// never stored here.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CredentialRef {
    /// Opaque vault key/handle resolved by Company OS at call time.
    pub vault_key: String,
}

/// Provider/model coordinates for a message or model change. Deliberately has
/// no `api_key` field — credentials are referenced, never inlined.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProviderRef {
    pub provider: String,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential_ref: Option<CredentialRef>,
}

/// Terminal status of a tool result.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolResultStatus {
    Ok,
    Error,
    Cancelled,
}

/// The typed payload of a dialogue event. Internally tagged so the discriminant
/// travels with the data and cannot be silently reinterpreted.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DialogueEventPayload {
    /// Opens a thread. Exactly one header is expected as the thread root.
    Header {
        thread_title: String,
        created_by: String,
        provider: ProviderRef,
    },
    UserMessage {
        text: String,
    },
    AssistantMessage {
        text: String,
        provider: ProviderRef,
    },
    ToolCall {
        call_id: String,
        tool_name: String,
        arguments: serde_json::Value,
    },
    ToolResult {
        call_id: String,
        tool_name: String,
        status: ToolResultStatus,
        output: serde_json::Value,
        duration_ms: u64,
    },
    ModelChange {
        from: ProviderRef,
        to: ProviderRef,
        reason: String,
    },
    Compaction {
        summary: String,
        source_event_ids: Vec<DialogueEventId>,
        loss_report: String,
    },
    BranchSummary {
        branch_point: DialogueEventId,
        note: String,
    },
    Label {
        key: String,
        value: String,
    },
    CustomReceipt {
        receipt_kind: String,
        detail: serde_json::Value,
    },
}

impl DialogueEventPayload {
    /// Stable discriminant string, useful for indexing and metrics.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Header { .. } => "header",
            Self::UserMessage { .. } => "user_message",
            Self::AssistantMessage { .. } => "assistant_message",
            Self::ToolCall { .. } => "tool_call",
            Self::ToolResult { .. } => "tool_result",
            Self::ModelChange { .. } => "model_change",
            Self::Compaction { .. } => "compaction",
            Self::BranchSummary { .. } => "branch_summary",
            Self::Label { .. } => "label",
            Self::CustomReceipt { .. } => "custom_receipt",
        }
    }

    /// SHA-256 hex over a canonical JSON encoding of this payload. Canonical
    /// means object keys are recursively sorted, so map/field insertion order
    /// cannot change the identity.
    pub fn content_hash(&self) -> String {
        let value = serde_json::to_value(self).expect("dialogue payload is always serializable");
        let canonical = canonicalize(value);
        let bytes = serde_json::to_vec(&canonical).expect("canonical json serializes");
        let mut hasher = Sha256::new();
        hasher.update(&bytes);
        format!("{:x}", hasher.finalize())
    }
}

/// Recursively sort object keys so that logically-equal JSON hashes equally
/// regardless of key insertion order or the `serde_json/preserve_order` feature.
fn canonicalize(value: serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::Object(map) => {
            let mut sorted = serde_json::Map::new();
            let mut entries: Vec<(String, serde_json::Value)> = map.into_iter().collect();
            entries.sort_by(|a, b| a.0.cmp(&b.0));
            for (k, v) in entries {
                sorted.insert(k, canonicalize(v));
            }
            serde_json::Value::Object(sorted)
        }
        serde_json::Value::Array(items) => {
            serde_json::Value::Array(items.into_iter().map(canonicalize).collect())
        }
        other => other,
    }
}

/// A single append-only dialogue event.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DialogueEvent {
    pub event_id: DialogueEventId,
    /// `None` for the thread root; otherwise the id of an earlier event in the
    /// same thread. Branches share a parent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<DialogueEventId>,
    pub sequence: EventSequence,
    pub timestamp_ms: u64,
    pub company_id: CompanyId,
    pub thread_id: ThreadId,
    /// SHA-256 hex of the payload. Set by [`DialogueEvent::new`].
    pub payload_hash: String,
    pub payload: DialogueEventPayload,
}

impl DialogueEvent {
    /// Build an event, computing its payload hash from the payload.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        event_id: DialogueEventId,
        parent_id: Option<DialogueEventId>,
        sequence: EventSequence,
        timestamp_ms: u64,
        company_id: CompanyId,
        thread_id: ThreadId,
        payload: DialogueEventPayload,
    ) -> Self {
        let payload_hash = payload.content_hash();
        Self {
            event_id,
            parent_id,
            sequence,
            timestamp_ms,
            company_id,
            thread_id,
            payload_hash,
            payload,
        }
    }

    /// True when the stored hash matches the current payload.
    pub fn payload_hash_is_valid(&self) -> bool {
        self.payload.content_hash() == self.payload_hash
    }
}

/// Structural errors detected when assembling events into a thread tree.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DialogueTreeError {
    /// Two events share an `event_id`.
    DuplicateEventId(DialogueEventId),
    /// An event belongs to a different company/thread than the tree.
    ThreadMismatch { event: DialogueEventId },
    /// A `parent_id` does not reference any event in this thread (covers
    /// cross-thread parents, whose target is absent from this thread's set).
    DanglingParent {
        event: DialogueEventId,
        parent: DialogueEventId,
    },
    /// A parent's sequence is not strictly smaller than its child's.
    ParentNotBeforeChild {
        event: DialogueEventId,
        parent: DialogueEventId,
    },
    /// Two events share a sequence number, or ordering is not strictly
    /// increasing in append order.
    NonMonotonicSequence {
        event: DialogueEventId,
        sequence: EventSequence,
    },
    /// The stored payload hash does not match the payload.
    PayloadHashMismatch(DialogueEventId),
    /// The thread has zero or more than one root event (parent_id == None).
    RootCount(usize),
}

/// A validated, append-only dialogue thread. Construction enforces every
/// invariant in [`DialogueTreeError`]; branching (multiple children per parent)
/// is allowed.
#[derive(Clone, Debug)]
pub struct DialogueThread {
    company_id: CompanyId,
    thread_id: ThreadId,
    events: Vec<DialogueEvent>,
}

impl DialogueThread {
    /// Validate `events` (given in append order) into a thread rooted at a
    /// single header. `company_id`/`thread_id` bind the whole thread.
    pub fn from_events(
        company_id: CompanyId,
        thread_id: ThreadId,
        events: Vec<DialogueEvent>,
    ) -> Result<Self, DialogueTreeError> {
        let mut seen_ids: BTreeSet<DialogueEventId> = BTreeSet::new();
        let mut seen_sequences: BTreeSet<EventSequence> = BTreeSet::new();
        let mut last_sequence: Option<EventSequence> = None;
        let mut root_count = 0usize;

        // First pass: identity, thread binding, sequence monotonicity, hashes.
        for event in &events {
            if !seen_ids.insert(event.event_id) {
                return Err(DialogueTreeError::DuplicateEventId(event.event_id));
            }
            if event.company_id != company_id || event.thread_id != thread_id {
                return Err(DialogueTreeError::ThreadMismatch {
                    event: event.event_id,
                });
            }
            if !event.payload_hash_is_valid() {
                return Err(DialogueTreeError::PayloadHashMismatch(event.event_id));
            }
            if !seen_sequences.insert(event.sequence)
                || last_sequence.is_some_and(|prev| event.sequence <= prev)
            {
                return Err(DialogueTreeError::NonMonotonicSequence {
                    event: event.event_id,
                    sequence: event.sequence,
                });
            }
            last_sequence = Some(event.sequence);
            if event.parent_id.is_none() {
                root_count += 1;
            }
        }

        if root_count != 1 {
            return Err(DialogueTreeError::RootCount(root_count));
        }

        // Second pass: parent links are closed and precede their children.
        for event in &events {
            if let Some(parent) = event.parent_id {
                let parent_event = events
                    .iter()
                    .find(|candidate| candidate.event_id == parent)
                    .ok_or(DialogueTreeError::DanglingParent {
                        event: event.event_id,
                        parent,
                    })?;
                if parent_event.sequence >= event.sequence {
                    return Err(DialogueTreeError::ParentNotBeforeChild {
                        event: event.event_id,
                        parent,
                    });
                }
            }
        }

        Ok(Self {
            company_id,
            thread_id,
            events,
        })
    }

    pub fn company_id(&self) -> CompanyId {
        self.company_id
    }

    pub fn thread_id(&self) -> ThreadId {
        self.thread_id
    }

    pub fn events(&self) -> &[DialogueEvent] {
        &self.events
    }

    /// Direct children of `parent` (multiple => a branch point).
    pub fn children_of(&self, parent: DialogueEventId) -> Vec<&DialogueEvent> {
        self.events
            .iter()
            .filter(|event| event.parent_id == Some(parent))
            .collect()
    }

    /// Events with no children — the tips of every branch.
    pub fn leaves(&self) -> Vec<&DialogueEvent> {
        let has_child: BTreeSet<DialogueEventId> = self
            .events
            .iter()
            .filter_map(|event| event.parent_id)
            .collect();
        self.events
            .iter()
            .filter(|event| !has_child.contains(&event.event_id))
            .collect()
    }

    /// The highest-sequence leaf — the default "active" branch tip.
    pub fn active_leaf(&self) -> Option<&DialogueEvent> {
        self.leaves().into_iter().max_by_key(|event| event.sequence)
    }

    /// Next sequence value to assign when appending.
    pub fn next_sequence(&self) -> EventSequence {
        self.events
            .iter()
            .map(|event| event.sequence)
            .max()
            .map_or(0, |max| max + 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn company() -> CompanyId {
        CompanyId::new(Uuid::from_u128(0x0000_0000_0000_0000_0000_0000_0000_00AA))
    }

    fn thread() -> ThreadId {
        ThreadId::new(Uuid::from_u128(0x0000_0000_0000_0000_0000_0000_0000_00BB))
    }

    fn id(n: u128) -> DialogueEventId {
        DialogueEventId::new(Uuid::from_u128(n))
    }

    fn header_event(seq: EventSequence, event: DialogueEventId) -> DialogueEvent {
        DialogueEvent::new(
            event,
            None,
            seq,
            1_000 + seq,
            company(),
            thread(),
            DialogueEventPayload::Header {
                thread_title: "Design review".to_string(),
                created_by: "operator".to_string(),
                provider: ProviderRef {
                    provider: "anthropic".to_string(),
                    model: "claude-opus-4-8".to_string(),
                    credential_ref: Some(CredentialRef {
                        vault_key: "vault://companies/aa/anthropic".to_string(),
                    }),
                },
            },
        )
    }

    fn user_event(
        seq: EventSequence,
        event: DialogueEventId,
        parent: DialogueEventId,
        text: &str,
    ) -> DialogueEvent {
        DialogueEvent::new(
            event,
            Some(parent),
            seq,
            1_000 + seq,
            company(),
            thread(),
            DialogueEventPayload::UserMessage {
                text: text.to_string(),
            },
        )
    }

    #[test]
    fn payload_hash_is_stable_across_map_insertion_order() {
        let left = DialogueEventPayload::ToolCall {
            call_id: "c1".to_string(),
            tool_name: "search".to_string(),
            arguments: serde_json::json!({ "b": 2, "a": 1 }),
        };
        let right = DialogueEventPayload::ToolCall {
            call_id: "c1".to_string(),
            tool_name: "search".to_string(),
            arguments: serde_json::json!({ "a": 1, "b": 2 }),
        };
        assert_eq!(left.content_hash(), right.content_hash());
    }

    #[test]
    fn payload_hash_changes_with_content() {
        let a = DialogueEventPayload::UserMessage {
            text: "hello".to_string(),
        };
        let b = DialogueEventPayload::UserMessage {
            text: "goodbye".to_string(),
        };
        assert_ne!(a.content_hash(), b.content_hash());
    }

    #[test]
    fn event_round_trips_through_json_stably() {
        let event = header_event(0, id(1));
        let json = serde_json::to_string(&event).unwrap();
        let restored: DialogueEvent = serde_json::from_str(&json).unwrap();
        assert_eq!(event, restored);
        assert!(restored.payload_hash_is_valid());
    }

    #[test]
    fn no_event_serialization_contains_an_api_key_field() {
        // Credential safety: only vault references are serializable, never a key.
        let event = header_event(0, id(1));
        let json = serde_json::to_string(&event).unwrap();
        assert!(
            !json.contains("api_key"),
            "serialized event leaked an api_key: {json}"
        );
        assert!(json.contains("vault_key"));
    }

    #[test]
    fn valid_linear_thread_is_accepted() {
        let events = vec![
            header_event(0, id(1)),
            user_event(1, id(2), id(1), "first"),
            user_event(2, id(3), id(2), "second"),
        ];
        let thread = DialogueThread::from_events(company(), thread(), events).unwrap();
        assert_eq!(thread.next_sequence(), 3);
        assert_eq!(thread.active_leaf().unwrap().event_id, id(3));
    }

    #[test]
    fn branching_from_a_committed_event_is_allowed() {
        // Two children share parent id(1): a branch point.
        let events = vec![
            header_event(0, id(1)),
            user_event(1, id(2), id(1), "branch A"),
            user_event(2, id(3), id(1), "branch B"),
        ];
        let thread = DialogueThread::from_events(company(), thread(), events).unwrap();
        assert_eq!(thread.children_of(id(1)).len(), 2);
        let leaf_ids: BTreeSet<_> = thread.leaves().iter().map(|e| e.event_id).collect();
        assert_eq!(leaf_ids, BTreeSet::from([id(2), id(3)]));
        // Active leaf is the highest-sequence tip.
        assert_eq!(thread.active_leaf().unwrap().event_id, id(3));
    }

    #[test]
    fn duplicate_event_ids_are_rejected() {
        let events = vec![
            header_event(0, id(1)),
            user_event(1, id(2), id(1), "a"),
            user_event(2, id(2), id(1), "dup"),
        ];
        let err = DialogueThread::from_events(company(), thread(), events).unwrap_err();
        assert_eq!(err, DialogueTreeError::DuplicateEventId(id(2)));
    }

    #[test]
    fn dangling_parent_is_rejected() {
        let events = vec![
            header_event(0, id(1)),
            user_event(1, id(2), id(99), "orphan"),
        ];
        let err = DialogueThread::from_events(company(), thread(), events).unwrap_err();
        assert_eq!(
            err,
            DialogueTreeError::DanglingParent {
                event: id(2),
                parent: id(99),
            }
        );
    }

    #[test]
    fn cross_thread_parent_is_rejected() {
        // A child in this thread points to a parent that lives in another
        // thread. That parent is absent from this thread's set, so it is a
        // dangling (cross-thread) parent.
        let other_thread = ThreadId::new(Uuid::from_u128(0xCC));
        let foreign_parent = DialogueEvent::new(
            id(1),
            None,
            0,
            1_000,
            company(),
            other_thread,
            DialogueEventPayload::UserMessage {
                text: "in another thread".to_string(),
            },
        );
        let child = user_event(1, id(2), id(1), "references foreign parent");
        // The foreign parent must not be admitted into this thread (ThreadMismatch),
        // and even excluding it the child's parent is dangling.
        let mismatch = DialogueThread::from_events(
            company(),
            thread(),
            vec![
                header_event(0, id(3)),
                foreign_parent.clone(),
                child.clone(),
            ],
        )
        .unwrap_err();
        assert_eq!(mismatch, DialogueTreeError::ThreadMismatch { event: id(1) });

        let dangling =
            DialogueThread::from_events(company(), thread(), vec![header_event(0, id(3)), child])
                .unwrap_err();
        assert_eq!(
            dangling,
            DialogueTreeError::DanglingParent {
                event: id(2),
                parent: id(1),
            }
        );
    }

    #[test]
    fn non_monotonic_sequence_is_rejected() {
        let events = vec![
            header_event(5, id(1)),
            user_event(5, id(2), id(1), "same seq"),
        ];
        let err = DialogueThread::from_events(company(), thread(), events).unwrap_err();
        assert_eq!(
            err,
            DialogueTreeError::NonMonotonicSequence {
                event: id(2),
                sequence: 5,
            }
        );
    }

    #[test]
    fn parent_after_child_is_rejected() {
        // parent_id references an event with a higher sequence than the child.
        let header = header_event(0, id(1));
        let child = user_event(1, id(2), id(3), "child before parent");
        let parent = user_event(2, id(3), id(1), "late parent");
        let err = DialogueThread::from_events(company(), thread(), vec![header, child, parent])
            .unwrap_err();
        assert_eq!(
            err,
            DialogueTreeError::ParentNotBeforeChild {
                event: id(2),
                parent: id(3),
            }
        );
    }

    #[test]
    fn tampered_payload_hash_is_rejected() {
        let mut event = user_event(1, id(2), id(1), "original");
        event.payload_hash = "deadbeef".to_string();
        let err =
            DialogueThread::from_events(company(), thread(), vec![header_event(0, id(1)), event])
                .unwrap_err();
        assert_eq!(err, DialogueTreeError::PayloadHashMismatch(id(2)));
    }

    #[test]
    fn missing_or_multiple_roots_are_rejected() {
        // Zero roots: the only event has a parent.
        let zero = DialogueThread::from_events(
            company(),
            thread(),
            vec![user_event(0, id(2), id(9), "no header")],
        )
        .unwrap_err();
        assert_eq!(zero, DialogueTreeError::RootCount(0));

        // Two roots: two headers with no parent.
        let two = DialogueThread::from_events(
            company(),
            thread(),
            vec![header_event(0, id(1)), header_event(1, id(2))],
        )
        .unwrap_err();
        assert_eq!(two, DialogueTreeError::RootCount(2));
    }
}
