//! Legacy coder-session → dialogue-store migration (Task 8).
//!
//! Dual-read migration: the legacy JSON session is mapped into an append-only
//! [`DialogueStore`], verified by count and source hash, and summarized in a
//! [`MigrationReceipt`]. The original session is never deleted here — callers
//! retain it until verification passes and may fall back to it (degraded mode)
//! when the new store is missing or unverifiable.
//!
//! Credential defect closed: the legacy `ProviderConfig.api_key` is NEVER
//! carried into the new store — only a vault-reference-free `ProviderRef`.

use crate::coder_assistant::{Message, MessageRole, Session};
use hsm_core::dialogue_event::{
    DialogueEvent, DialogueEventId, DialogueEventPayload, ProviderRef, ThreadId, ToolResultStatus,
};
use hsm_core::CompanyId;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::path::Path;
use uuid::Uuid;

use super::dialogue_store::{DialogueStore, DialogueStoreError};

/// Receipt proving what the migration did; persisted beside the new store.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MigrationReceipt {
    pub schema: String,
    pub session_id: String,
    /// SHA-256 of the source session JSON with `api_key` nulled first.
    pub source_hash: String,
    pub source_message_count: usize,
    pub migrated_event_count: usize,
    /// True when the legacy session carried a raw api_key that was stripped.
    pub api_key_stripped: bool,
    pub verified: bool,
}

/// Result of a dual-read load.
#[derive(Debug)]
pub enum DialogueRead {
    /// The migrated store verified and is authoritative.
    Store(DialogueStore),
    /// The store is missing/unverified — the legacy sidecar remains the
    /// operator-visible (degraded) source of truth.
    LegacyFallback { degraded_reason: String },
}

fn source_hash(session: &Session) -> Result<(String, bool), serde_json::Error> {
    let mut value = serde_json::to_value(session)?;
    let had_key = value
        .get("provider_config")
        .and_then(|p| p.get("api_key"))
        .is_some_and(|k| !k.is_null());
    if let Some(config) = value.get_mut("provider_config") {
        if let Some(obj) = config.as_object_mut() {
            obj.insert("api_key".to_string(), serde_json::Value::Null);
        }
    }
    let bytes = serde_json::to_vec(&value)?;
    Ok((format!("{:x}", Sha256::digest(bytes)), had_key))
}

fn provider_ref(session: &Session) -> ProviderRef {
    ProviderRef {
        provider: session.provider_config.name.clone(),
        model: session.provider_config.model.clone(),
        // Raw keys are a migration defect; reference nothing rather than leak.
        credential_ref: None,
    }
}

fn message_payloads(
    message: &Message,
    provider: &ProviderRef,
    message_index: usize,
) -> Vec<DialogueEventPayload> {
    let mut payloads = Vec::new();
    match message.role {
        MessageRole::System => payloads.push(DialogueEventPayload::CustomReceipt {
            receipt_kind: "legacy_system_message".to_string(),
            detail: json!({ "content": message.content }),
        }),
        MessageRole::User => payloads.push(DialogueEventPayload::UserMessage {
            text: message.content.clone(),
        }),
        MessageRole::Assistant => payloads.push(DialogueEventPayload::AssistantMessage {
            text: message.content.clone(),
            provider: provider.clone(),
        }),
        MessageRole::Tool => payloads.push(DialogueEventPayload::ToolResult {
            // Legacy Tool-role messages carry no call id; synthesize a stable,
            // per-message-index one so multiple Tool messages in one session
            // don't collide on the same literal call_id.
            call_id: format!("legacy-tool-message-{message_index}"),
            tool_name: "legacy".to_string(),
            status: ToolResultStatus::Ok,
            output: json!(message.content),
            duration_ms: 0,
        }),
    }
    for call in message.tool_calls.iter().flatten() {
        payloads.push(DialogueEventPayload::ToolCall {
            call_id: call.id.clone(),
            tool_name: call.name.clone(),
            arguments: call.arguments.clone(),
        });
    }
    for (index, result) in message.tool_results.iter().flatten().enumerate() {
        payloads.push(DialogueEventPayload::ToolResult {
            // Legacy results carry no call id; synthesize a stable one.
            call_id: format!("legacy-result-{index}"),
            tool_name: "legacy".to_string(),
            status: if result.success {
                ToolResultStatus::Ok
            } else {
                ToolResultStatus::Error
            },
            output: json!({ "output": result.output, "error": result.error }),
            duration_ms: result.execution_time_ms,
        });
    }
    payloads
}

/// Migrate a legacy session into a fresh store at `store_dir`, writing a
/// `migration-receipt.json` beside the segments. The legacy JSON is untouched.
pub fn migrate_session(
    session: &Session,
    company_id: CompanyId,
    store_dir: &Path,
) -> Result<MigrationReceipt, DialogueStoreError> {
    let (hash, had_key) = source_hash(session)?;
    let thread_id = ThreadId::new(Uuid::parse_str(&session.id).map_err(|_| {
        DialogueStoreError::Tree(format!(
            "session id '{}' is not a valid UUID; refusing to mint a random thread id",
            session.id
        ))
    })?);
    let provider = provider_ref(session);

    let mut store = DialogueStore::open(store_dir)?;
    if store.event_count() > 0 {
        return Err(DialogueStoreError::Tree(
            "migration target store already contains events".into(),
        ));
    }

    let mut sequence: u64 = 0;
    let mut parent: Option<DialogueEventId> = None;
    let mut append = |payload: DialogueEventPayload,
                      timestamp: u64,
                      store: &mut DialogueStore|
     -> Result<(), DialogueStoreError> {
        let id = DialogueEventId::new(Uuid::new_v4());
        let event = DialogueEvent::new(
            id, parent, sequence, timestamp, company_id, thread_id, payload,
        );
        store.append(&event)?;
        parent = Some(id);
        sequence += 1;
        Ok(())
    };

    append(
        DialogueEventPayload::Header {
            thread_title: session.name.clone(),
            created_by: "migration".to_string(),
            provider: provider.clone(),
        },
        session.created_at,
        &mut store,
    )?;
    for (message_index, message) in session.messages.iter().enumerate() {
        for payload in message_payloads(message, &provider, message_index) {
            append(payload, message.timestamp, &mut store)?;
        }
    }

    // Verify only after releasing the migration writer ownership.
    drop(store);
    let reloaded = DialogueStore::open(store_dir)?;
    let thread = reloaded.load_thread()?;
    let verified = thread.is_some() && reloaded.event_count() == sequence as usize && sequence > 0;

    let receipt = MigrationReceipt {
        schema: "company_os.dialogue_migration_receipt.v1".to_string(),
        session_id: session.id.clone(),
        source_hash: hash,
        source_message_count: session.messages.len(),
        migrated_event_count: reloaded.event_count(),
        api_key_stripped: had_key,
        verified,
    };
    std::fs::write(
        store_dir.join("migration-receipt.json"),
        serde_json::to_vec_pretty(&receipt)?,
    )?;
    if !verified {
        return Err(DialogueStoreError::Tree(
            "migration verification failed; legacy session remains authoritative".into(),
        ));
    }
    Ok(receipt)
}

/// Read the persisted migration receipt beside the store, if present and parseable.
pub fn read_receipt(store_dir: &Path) -> Option<MigrationReceipt> {
    std::fs::read_to_string(store_dir.join("migration-receipt.json"))
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
}

/// Dual-read: prefer a verified migrated store; otherwise report an explicit
/// degraded fallback to the legacy sidecar.
pub fn load_with_fallback(store_dir: &Path) -> DialogueRead {
    let receipt = read_receipt(store_dir);
    match receipt {
        Some(receipt) if receipt.verified => match DialogueStore::open(store_dir) {
            Ok(store) if store.event_count() == receipt.migrated_event_count => {
                DialogueRead::Store(store)
            }
            Ok(store) => DialogueRead::LegacyFallback {
                degraded_reason: format!(
                    "store event count {} does not match receipt {} (stale sidecar)",
                    store.event_count(),
                    receipt.migrated_event_count
                ),
            },
            Err(error) => DialogueRead::LegacyFallback {
                degraded_reason: format!("store unreadable: {error}"),
            },
        },
        Some(_) => DialogueRead::LegacyFallback {
            degraded_reason: "migration receipt present but unverified".to_string(),
        },
        None => DialogueRead::LegacyFallback {
            degraded_reason: "no migration receipt".to_string(),
        },
    }
}

/// Dual-read bound to a specific legacy session: the verified store is
/// authoritative only while the receipt's source hash still matches the
/// legacy content it was migrated from. Divergence (the legacy JSON changed
/// after the receipt was written) degrades back to the legacy sidecar.
pub fn load_verified_for_session(session: &Session, store_dir: &Path) -> DialogueRead {
    let read = load_with_fallback(store_dir);
    let DialogueRead::Store(store) = read else {
        return read;
    };
    let current_hash = match source_hash(session) {
        Ok((hash, _)) => hash,
        Err(error) => {
            return DialogueRead::LegacyFallback {
                degraded_reason: format!("legacy session unhashable: {error}"),
            };
        }
    };
    match read_receipt(store_dir) {
        Some(receipt) if receipt.source_hash == current_hash => DialogueRead::Store(store),
        Some(_) => DialogueRead::LegacyFallback {
            degraded_reason: "legacy session diverged from migration receipt".to_string(),
        },
        None => DialogueRead::LegacyFallback {
            degraded_reason: "migration receipt disappeared during read".to_string(),
        },
    }
}

/// Re-snapshot the store to match the current legacy session state.
///
/// The fresh store is migrated and verified in a temporary sibling directory
/// and only swapped into place afterwards; on any failure the legacy JSON
/// remains authoritative and dual-read keeps reporting an explicit degraded
/// state (a prior verified snapshot is restored when the swap fails).
pub fn refresh_store(
    session: &Session,
    company_id: CompanyId,
    store_dir: &Path,
) -> Result<MigrationReceipt, DialogueStoreError> {
    let file_name = store_dir
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| DialogueStoreError::Tree("store directory has no valid name".into()))?;
    let parent = store_dir.parent().unwrap_or_else(|| Path::new("."));
    let tmp = parent.join(format!("{file_name}.refresh-tmp"));
    let old = parent.join(format!("{file_name}.refresh-old"));
    let _ = std::fs::remove_dir_all(&tmp);
    let _ = std::fs::remove_dir_all(&old);

    let receipt = migrate_session(session, company_id, &tmp)?;
    if store_dir.exists() {
        std::fs::rename(store_dir, &old)?;
    }
    if let Err(error) = std::fs::rename(&tmp, store_dir) {
        // Restore the previous verified snapshot rather than leaving nothing.
        let _ = std::fs::rename(&old, store_dir);
        let _ = std::fs::remove_dir_all(&tmp);
        return Err(error.into());
    }
    let _ = std::fs::remove_dir_all(&old);
    Ok(receipt)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::coder_assistant::ProviderConfig;
    use std::fs;
    use std::path::PathBuf;

    fn tmp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("hsm-mig-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    fn legacy_session() -> Session {
        let mut session = Session::new("legacy chat").with_provider(ProviderConfig {
            api_key: Some("sk-super-secret".to_string()),
            ..ProviderConfig::default()
        });
        session.add_message(Message {
            role: MessageRole::User,
            content: "hello".to_string(),
            tool_calls: None,
            tool_results: None,
            timestamp: 1,
        });
        session.add_message(Message {
            role: MessageRole::Assistant,
            content: "hi there".to_string(),
            tool_calls: None,
            tool_results: None,
            timestamp: 2,
        });
        session
    }

    #[test]
    fn migration_verifies_counts_and_strips_api_key() {
        let dir = tmp("verify");
        let session = legacy_session();
        let receipt =
            migrate_session(&session, CompanyId::new(Uuid::from_u128(0xAA)), &dir).unwrap();
        assert!(receipt.verified);
        assert!(receipt.api_key_stripped);
        assert_eq!(receipt.source_message_count, 2);
        assert_eq!(receipt.migrated_event_count, 3); // header + 2 messages

        // The secret must be unreachable from every persisted byte.
        for entry in fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_file() {
                let raw = fs::read_to_string(&path).unwrap_or_default();
                assert!(
                    !raw.contains("sk-super-secret"),
                    "api_key leaked into {}",
                    path.display()
                );
            }
        }
    }

    #[test]
    fn source_hash_is_key_independent_but_content_sensitive() {
        let with_key = legacy_session();
        let mut without_key = with_key.clone();
        without_key.provider_config.api_key = None;
        assert_eq!(
            source_hash(&with_key).unwrap().0,
            source_hash(&without_key).unwrap().0,
            "hash must not depend on the stripped api_key"
        );
        let mut changed = with_key.clone();
        changed.messages[0].content = "different".to_string();
        assert_ne!(
            source_hash(&with_key).unwrap().0,
            source_hash(&changed).unwrap().0
        );
    }

    #[test]
    fn dual_read_prefers_verified_store_and_reports_degraded_fallbacks() {
        let dir = tmp("dualread");
        // No receipt at all → explicit fallback.
        assert!(matches!(
            load_with_fallback(&dir),
            DialogueRead::LegacyFallback { .. }
        ));

        let session = legacy_session();
        migrate_session(&session, CompanyId::new(Uuid::from_u128(0xAA)), &dir).unwrap();
        assert!(matches!(load_with_fallback(&dir), DialogueRead::Store(_)));

        // Stale sidecar: store mutated after receipt → degraded fallback.
        let mut store = DialogueStore::open(&dir).unwrap();
        let head = store.active_leaf_id().unwrap().unwrap();
        let extra = DialogueEvent::new(
            DialogueEventId::new(Uuid::new_v4()),
            Some(head),
            3,
            99,
            CompanyId::new(Uuid::from_u128(0xAA)),
            ThreadId::new(Uuid::parse_str(&session.id).unwrap()),
            DialogueEventPayload::UserMessage {
                text: "post-receipt".to_string(),
            },
        );
        store.append(&extra).unwrap();
        drop(store);
        match load_with_fallback(&dir) {
            DialogueRead::LegacyFallback { degraded_reason } => {
                assert!(
                    degraded_reason.contains("stale sidecar"),
                    "{degraded_reason}"
                );
            }
            other => panic!("expected degraded fallback, got {other:?}"),
        }
    }

    #[test]
    fn session_bound_dual_read_detects_legacy_divergence() {
        let dir = tmp("diverge");
        let session = legacy_session();
        migrate_session(&session, CompanyId::new(Uuid::from_u128(0xAA)), &dir).unwrap();
        assert!(matches!(
            load_verified_for_session(&session, &dir),
            DialogueRead::Store(_)
        ));

        // The legacy JSON changes after the receipt → store snapshot is stale.
        let mut diverged = session.clone();
        diverged.add_message(Message {
            role: MessageRole::User,
            content: "added after migration".to_string(),
            tool_calls: None,
            tool_results: None,
            timestamp: 3,
        });
        match load_verified_for_session(&diverged, &dir) {
            DialogueRead::LegacyFallback { degraded_reason } => {
                assert!(degraded_reason.contains("diverged"), "{degraded_reason}");
            }
            other => panic!("expected degraded fallback, got {other:?}"),
        }
    }

    #[test]
    fn refresh_store_reverifies_over_an_existing_snapshot() {
        let dir = tmp("refresh");
        let mut session = legacy_session();
        let first = refresh_store(&session, CompanyId::new(Uuid::from_u128(0xAA)), &dir).unwrap();
        assert!(first.verified);
        assert_eq!(first.migrated_event_count, 3);

        session.add_message(Message {
            role: MessageRole::User,
            content: "second save".to_string(),
            tool_calls: None,
            tool_results: None,
            timestamp: 3,
        });
        let second = refresh_store(&session, CompanyId::new(Uuid::from_u128(0xAA)), &dir).unwrap();
        assert!(second.verified);
        assert_eq!(second.migrated_event_count, 4);
        assert_ne!(first.source_hash, second.source_hash);

        // The refreshed snapshot is the verified read for the current session,
        // and no temp/old directories linger.
        assert!(matches!(
            load_verified_for_session(&session, &dir),
            DialogueRead::Store(_)
        ));
        let parent = dir.parent().unwrap();
        let name = dir.file_name().unwrap().to_str().unwrap();
        assert!(!parent.join(format!("{name}.refresh-tmp")).exists());
        assert!(!parent.join(format!("{name}.refresh-old")).exists());
    }

    #[test]
    fn migration_refuses_a_non_empty_target() {
        let dir = tmp("nonempty");
        let session = legacy_session();
        migrate_session(&session, CompanyId::new(Uuid::from_u128(0xAA)), &dir).unwrap();
        let again = migrate_session(&session, CompanyId::new(Uuid::from_u128(0xAA)), &dir);
        assert!(matches!(again, Err(DialogueStoreError::Tree(_))));
    }

    // ── Dual-read acceptance sweep ────────────────────────────────────────────
    // The verified store must reconstruct the legacy conversation exactly
    // (acceptance: "exact active-leaf restoration"), so a reader served the
    // verified store sees the same turns, in order, as the legacy JSON.
    #[test]
    fn acceptance_verified_store_reconstructs_legacy_conversation_exactly() {
        let dir = tmp("acceptance-equiv");
        let session = legacy_session();
        migrate_session(&session, CompanyId::new(Uuid::from_u128(0xAA)), &dir).unwrap();

        let store = DialogueStore::open(&dir).unwrap();
        let events = store.materialize().unwrap();

        // Header opens the thread; then one event per legacy message, in order.
        assert_eq!(events.first().unwrap().payload.kind(), "header");
        let turns: Vec<(&str, String)> = events
            .iter()
            .filter_map(|e| match &e.payload {
                DialogueEventPayload::UserMessage { text } => Some(("user", text.clone())),
                DialogueEventPayload::AssistantMessage { text, .. } => {
                    Some(("assistant", text.clone()))
                }
                _ => None,
            })
            .collect();
        let expected: Vec<(&str, String)> = session
            .messages
            .iter()
            .map(|m| {
                let role = match m.role {
                    MessageRole::User => "user",
                    MessageRole::Assistant => "assistant",
                    _ => "other",
                };
                (role, m.content.clone())
            })
            .collect();
        assert_eq!(
            turns, expected,
            "verified store must restore the legacy turns exactly"
        );

        // Release this inspection owner before the independent dual-read opens the store.
        drop(store);
        // And that reconstruction is what dual-read actually serves.
        assert!(matches!(
            load_verified_for_session(&session, &dir),
            DialogueRead::Store(_)
        ));
    }

    // A byte-corrupted sidecar segment must degrade to the legacy source, never
    // silently serve a truncated/garbled thread.
    #[test]
    fn acceptance_corrupted_sidecar_degrades_to_legacy() {
        let dir = tmp("acceptance-corrupt");
        let session = legacy_session();
        migrate_session(&session, CompanyId::new(Uuid::from_u128(0xAA)), &dir).unwrap();

        // Overwrite the segment with a garbled frame the integrity chain rejects.
        let seg = dir.join("segment-00000000.ndjson");
        assert!(seg.exists());
        fs::write(&seg, b"{not valid ndjson at all\n\x00\x01corrupt").unwrap();

        match load_verified_for_session(&session, &dir) {
            DialogueRead::LegacyFallback { degraded_reason } => {
                assert!(!degraded_reason.is_empty(), "degrade must carry a reason");
            }
            DialogueRead::Store(_) => panic!("corrupted sidecar must not be served as verified"),
        }
    }
}
