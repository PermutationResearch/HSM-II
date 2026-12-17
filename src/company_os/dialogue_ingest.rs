//! Recoverable ingestion of already-scrubbed AgentChat turns.
use super::dialogue_store::DialogueStore;
use hsm_core::dialogue_event::{DialogueEvent, DialogueEventPayload, ProviderRef, ThreadId};
use hsm_core::CompanyId;
use serde_json::{json, Value};
use uuid::Uuid;
pub const AGENT_CHAT_TURN_KIND: &str = "agent_chat_turn";

/// Persist a scrubbed turn as one recoverable batch. Turn ids bind to the
/// normalized payload; retries verify the content rather than trusting a marker.
#[allow(clippy::too_many_arguments)]
pub fn ingest_redacted_agent_chat_turn(
    store: &mut DialogueStore,
    session_id: &str,
    company_id: CompanyId,
    turn_id: &str,
    title: &str,
    provider: &ProviderRef,
    operator_text: &str,
    assistant_text: Option<&str>,
    created_by: &str,
    now_ms: u64,
) -> Result<u32, DialogueStoreErrorShim> {
    use hsm_core::dialogue_event::DialogueEventId;
    use sha2::{Digest, Sha256};
    let committed = store.load_events().map_err(DialogueStoreErrorShim::from)?;
    if committed
        .first()
        .is_some_and(|e| e.company_id != company_id)
    {
        return Err(DialogueStoreErrorShim("dialogue company mismatch".into()));
    }
    let thread_id = committed.first().map(|e| e.thread_id).unwrap_or_else(|| {
        ThreadId(Uuid::parse_str(session_id).unwrap_or_else(|_| Uuid::new_v4()))
    });
    let provider = ProviderRef {
        provider: provider.provider.clone(),
        model: provider.model.clone(),
        credential_ref: None,
    };
    let mut messages = vec![DialogueEventPayload::UserMessage {
        text: operator_text.to_owned(),
    }];
    if let Some(reply) = assistant_text.filter(|text| !text.trim().is_empty()) {
        messages.push(DialogueEventPayload::AssistantMessage {
            text: reply.to_owned(),
            provider: provider.clone(),
        });
    }
    let canonical = serde_json::to_vec(&(
        company_id, session_id, turn_id, title, created_by, &provider, &messages,
    ))
    .map_err(|e| DialogueStoreErrorShim(e.to_string()))?;
    let request_hash = format!("{:x}", Sha256::digest(canonical));
    let markers: Vec<_> = committed
        .iter()
        .filter(|event| match &event.payload {
            DialogueEventPayload::CustomReceipt {
                receipt_kind,
                detail,
            } => {
                receipt_kind == AGENT_CHAT_TURN_KIND
                    && detail.get("turn_id").and_then(Value::as_str) == Some(turn_id)
            }
            _ => false,
        })
        .collect();
    if markers.len() > 1 {
        return Err(DialogueStoreErrorShim(
            "duplicate turn markers require reconciliation".into(),
        ));
    }
    let mut payloads = Vec::new();
    let mut parent = store
        .active_leaf_id()
        .map_err(DialogueStoreErrorShim::from)?;
    if let Some(marker) = markers.first() {
        if let DialogueEventPayload::CustomReceipt { detail, .. } = &marker.payload {
            if detail
                .get("request_hash")
                .is_some_and(|hash| hash.as_str() != Some(request_hash.as_str()))
            {
                return Err(DialogueStoreErrorShim(
                    "turn id already binds a different payload".into(),
                ));
            }
        }
        parent = Some(marker.event_id);
        for (index, expected) in messages.iter().enumerate() {
            let children: Vec<_> = committed
                .iter()
                .filter(|event| event.parent_id == parent)
                .collect();
            if children.is_empty() {
                payloads.extend_from_slice(&messages[index..]);
                break;
            }
            if children.len() != 1 || children[0].payload != *expected {
                return Err(DialogueStoreErrorShim(
                    "incomplete or conflicting turn requires reconciliation".into(),
                ));
            }
            parent = Some(children[0].event_id);
        }
        if payloads.is_empty() {
            // In particular, a no-assistant retry cannot hide a persisted reply.
            if committed.iter().any(|event| {
                event.parent_id == parent
                    && matches!(event.payload, DialogueEventPayload::AssistantMessage { .. })
            }) {
                return Err(DialogueStoreErrorShim(
                    "turn id already binds an assistant reply".into(),
                ));
            }
            return Ok(0);
        }
    } else {
        if committed.is_empty() {
            payloads.push(DialogueEventPayload::Header {
                thread_title: title.to_owned(),
                created_by: created_by.to_owned(),
                provider: provider.clone(),
            });
        }
        payloads.push(DialogueEventPayload::CustomReceipt {
            receipt_kind: AGENT_CHAT_TURN_KIND.to_owned(),
            detail: json!({"turn_id": turn_id, "source": "agent_chat_harness", "request_hash": request_hash}),
        });
        payloads.extend(messages);
    }
    let first_sequence = committed
        .iter()
        .map(|event| event.sequence)
        .max()
        .map_or(0, |seq| seq + 1);
    let mut batch = Vec::with_capacity(payloads.len());
    for (payload, sequence) in payloads.into_iter().zip(first_sequence..) {
        let event = DialogueEvent::new(
            DialogueEventId(Uuid::new_v4()),
            parent,
            sequence,
            now_ms,
            company_id,
            thread_id,
            payload,
        );
        parent = Some(event.event_id);
        batch.push(event);
    }
    store
        .append_batch(&batch)
        .map_err(DialogueStoreErrorShim::from)?;
    Ok(batch.len() as u32)
}

/// Thin error wrapper so the pure ingest fn does not depend on the HTTP error
/// tuple. Carries the store error message.
#[derive(Debug)]
pub struct DialogueStoreErrorShim(pub String);

impl From<super::dialogue_store::DialogueStoreError> for DialogueStoreErrorShim {
    fn from(e: super::dialogue_store::DialogueStoreError) -> Self {
        Self(e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hsm_core::dialogue_event::DialogueEventId;

    fn provider() -> ProviderRef {
        ProviderRef {
            provider: "test".into(),
            model: "test".into(),
            credential_ref: None,
        }
    }

    fn ingest(store: &mut DialogueStore, text: &str) -> Result<u32, DialogueStoreErrorShim> {
        ingest_redacted_agent_chat_turn(
            store,
            "session",
            CompanyId(Uuid::from_u128(1)),
            "turn",
            "title",
            &provider(),
            text,
            Some("reply"),
            "owner",
            1000,
        )
    }

    #[test]
    fn turn_retry_rejects_conflicting_payload() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = DialogueStore::open(dir.path()).unwrap();
        ingest(&mut store, "original").unwrap();
        assert!(
            ingest(&mut store, "different").is_err(),
            "turn id cannot authorize replacement text"
        );
        assert_eq!(store.event_count(), 4);
    }

    #[test]
    fn legacy_marker_only_retry_repairs_the_turn() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = DialogueStore::open(dir.path()).unwrap();
        let company = CompanyId(Uuid::from_u128(1));
        let thread = ThreadId(Uuid::from_u128(2));
        let header = DialogueEvent::new(
            DialogueEventId(Uuid::new_v4()),
            None,
            0,
            1000,
            company,
            thread,
            DialogueEventPayload::Header {
                thread_title: "title".into(),
                created_by: "owner".into(),
                provider: provider(),
            },
        );
        store.append(&header).unwrap();
        let marker = DialogueEvent::new(
            DialogueEventId(Uuid::new_v4()),
            Some(header.event_id),
            1,
            1000,
            company,
            thread,
            DialogueEventPayload::CustomReceipt {
                receipt_kind: AGENT_CHAT_TURN_KIND.into(),
                detail: json!({"turn_id": "turn"}),
            },
        );
        store.append(&marker).unwrap();
        drop(store);
        let mut store = DialogueStore::open(dir.path()).unwrap();
        assert_eq!(
            ingest(&mut store, "original").unwrap(),
            2,
            "marker is not turn completion"
        );
        assert_eq!(store.event_count(), 4);
        assert_eq!(ingest(&mut store, "original").unwrap(), 0);
        assert!(
            store.load_thread().is_ok(),
            "repair retains the original thread identity"
        );
    }

    #[test]
    fn new_turns_follow_the_selected_branch_after_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = DialogueStore::open(dir.path()).unwrap();
        ingest(&mut store, "first").unwrap();
        let header_id = store.load_events().unwrap()[0].event_id;
        store.rewind_to(header_id).unwrap();
        ingest_redacted_agent_chat_turn(
            &mut store,
            "session",
            CompanyId(Uuid::from_u128(1)),
            "second",
            "title",
            &provider(),
            "branch",
            None,
            "owner",
            2000,
        )
        .unwrap();
        drop(store);
        let store = DialogueStore::open(dir.path()).unwrap();
        assert_eq!(store.event_count(), 6);
        let active = store.materialize().unwrap();
        assert_eq!(active.len(), 3);
        assert!(matches!(&active.last().unwrap().payload,
            DialogueEventPayload::UserMessage { text } if text == "branch"));
        assert!(store.load_thread().is_ok());
    }
}
