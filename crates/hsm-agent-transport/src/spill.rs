//! Bounded model previews backed by a governed, session-scoped result store.
//!
//! The transport crate does not own Postgres or object storage. It owns the
//! narrow contract: a tool result larger than the model budget is persisted
//! before the model sees a UTF-8-safe head/tail preview, and the preview
//! carries an opaque locator rather than silently destroying the full result.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use sha2::{Digest, Sha256};

/// Store used by the transport boundary. Company OS can implement this with
/// its governed blob/artifact index; tests use [`MemorySpillStore`].
#[async_trait::async_trait]
pub trait SpillStore: Send + Sync {
    async fn put(
        &self,
        locator: &str,
        session_id: &str,
        call_id: &str,
        content: &str,
    ) -> Result<(), String>;
}

/// Optional read interface for stores that support addressable recall. A
/// store may remain write-only when policy forbids model-visible retrieval.
#[async_trait::async_trait]
pub trait RecallStore: SpillStore {
    async fn get(&self, locator: &str) -> Result<Option<String>, String>;
}

/// Deterministic in-memory store for focused contract tests.
#[derive(Default)]
pub struct MemorySpillStore {
    values: Mutex<HashMap<String, String>>,
}

impl MemorySpillStore {
    #[must_use]
    pub fn get(&self, locator: &str) -> Option<String> {
        self.values.lock().ok()?.get(locator).cloned()
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.values.lock().map(|values| values.len()).unwrap_or(0)
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.values
            .lock()
            .map(|values| values.is_empty())
            .unwrap_or(true)
    }
}

#[async_trait::async_trait]
impl SpillStore for MemorySpillStore {
    async fn put(
        &self,
        locator: &str,
        _session_id: &str,
        _call_id: &str,
        content: &str,
    ) -> Result<(), String> {
        let mut values = self
            .values
            .lock()
            .map_err(|_| "spill memory store lock poisoned".to_owned())?;
        values.insert(locator.to_owned(), content.to_owned());
        Ok(())
    }
}

#[async_trait::async_trait]
impl RecallStore for MemorySpillStore {
    async fn get(&self, locator: &str) -> Result<Option<String>, String> {
        Ok(MemorySpillStore::get(self, locator))
    }
}

/// Model-facing representation of a potentially oversized result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpilledToolResult {
    pub preview: String,
    pub locator: String,
    pub byte_size: usize,
    pub content_digest: String,
}

/// Tenant/run-bound authority needed by the Company OS adapter. The transport
/// passes the scope through without interpreting it, so a store cannot infer
/// tenant identity from a model or tool payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpillScope {
    pub company_id: String,
    pub run_id: String,
    pub task_id: Option<String>,
    pub trace_id: Option<String>,
}

impl SpilledToolResult {
    /// Text sent to the model after the complete result has been persisted.
    #[must_use]
    pub fn model_text(&self) -> String {
        if self.locator.is_empty() {
            return self.preview.clone();
        }
        format!(
            "{}\n\n[complete result available at {}; bytes={}; digest={}]",
            self.preview, self.locator, self.byte_size, self.content_digest
        )
    }
}

/// Persist the complete result, then return a bounded preview and opaque
/// session/call-bound locator. The full content is never placed in the
/// returned preview once it exceeds `preview_bytes`.
pub async fn spill_tool_result(
    store: Arc<dyn SpillStore>,
    session_id: &str,
    turn: u64,
    call_id: &str,
    content: &str,
    preview_bytes: usize,
) -> Result<SpilledToolResult, SpillError> {
    if session_id.trim().is_empty() || call_id.trim().is_empty() {
        return Err(SpillError::InvalidIdentity);
    }
    let bytes = content.as_bytes();
    if bytes.len() <= preview_bytes {
        return Ok(SpilledToolResult {
            preview: content.to_owned(),
            locator: String::new(),
            byte_size: bytes.len(),
            content_digest: digest(content),
        });
    }
    let locator = format!(
        "hsm-spill://{}/{}/{}",
        encode_segment(session_id),
        turn,
        encode_segment(call_id)
    );
    store
        .put(&locator, session_id, call_id, content)
        .await
        .map_err(SpillError::Store)?;
    let head_budget = preview_bytes.saturating_add(1) / 2;
    let tail_budget = preview_bytes / 2;
    let head = safe_prefix(content, head_budget);
    let tail = safe_suffix(content, tail_budget);
    let omitted = bytes
        .len()
        .saturating_sub(head.len().saturating_add(tail.len()));
    let preview = format!("{head}\n[... {omitted} bytes omitted ...]\n{tail}");
    Ok(SpilledToolResult {
        preview,
        locator,
        byte_size: bytes.len(),
        content_digest: digest(content),
    })
}

/// Retrieves one previously spilled result only when the opaque locator is in
/// the caller's session namespace and the complete content still matches the
/// checkpointed digest.
pub async fn recall_tool_result(
    store: Arc<dyn RecallStore>,
    session_id: &str,
    locator: &str,
    expected_digest: &str,
) -> Result<String, RecallError> {
    if session_id.trim().is_empty() || locator.trim().is_empty() {
        return Err(RecallError::InvalidIdentity);
    }
    let expected_prefix = format!("hsm-spill://{}/", encode_segment(session_id));
    if !locator.starts_with(&expected_prefix) {
        return Err(RecallError::OutOfScope);
    }
    let content = store
        .get(locator)
        .await
        .map_err(RecallError::Store)?
        .ok_or(RecallError::NotFound)?;
    let actual_digest = digest(&content);
    if actual_digest != expected_digest {
        return Err(RecallError::DigestMismatch {
            expected: expected_digest.to_owned(),
            actual: actual_digest,
        });
    }
    Ok(content)
}

#[derive(Clone, Debug, thiserror::Error, Eq, PartialEq)]
pub enum RecallError {
    #[error("recall session and locator identity must be non-empty")]
    InvalidIdentity,
    #[error("spill locator is outside the active session scope")]
    OutOfScope,
    #[error("spilled result was not found")]
    NotFound,
    #[error("spilled result digest mismatch: expected {expected}, actual {actual}")]
    DigestMismatch { expected: String, actual: String },
    #[error("governed recall store refused the read: {0}")]
    Store(String),
}

#[derive(Clone, Debug, thiserror::Error)]
pub enum SpillError {
    #[error("spill session and call identity must be non-empty")]
    InvalidIdentity,
    #[error("governed spill store refused the complete result: {0}")]
    Store(String),
}

fn safe_prefix(value: &str, max_bytes: usize) -> String {
    if max_bytes == 0 {
        return String::new();
    }
    let mut end = max_bytes.min(value.len());
    while end > 0 && !value.is_char_boundary(end) {
        end -= 1;
    }
    value[..end].to_owned()
}

fn safe_suffix(value: &str, max_bytes: usize) -> String {
    if max_bytes == 0 {
        return String::new();
    }
    let mut start = value.len().saturating_sub(max_bytes);
    while start < value.len() && !value.is_char_boundary(start) {
        start += 1;
    }
    value[start..].to_owned()
}

fn encode_segment(value: &str) -> String {
    value
        .chars()
        .map(|ch| match ch {
            'a'..='z' | 'A'..='Z' | '0'..='9' | '-' | '_' | '.' => ch,
            _ => '_',
        })
        .collect()
}

fn digest(value: &str) -> String {
    format!("sha256:{:x}", Sha256::digest(value.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn oversized_tool_results_get_preview_and_private_locator() {
        let store = Arc::new(MemorySpillStore::default());
        let result = spill_tool_result(
            store.clone(),
            "session-1",
            7,
            "call-1",
            "abcdefghijklmnopqrstuvwxyz",
            8,
        )
        .await
        .expect("spill result");
        assert!(result.preview.starts_with("abcd"));
        assert!(result.preview.ends_with("wxyz"));
        assert!(result.preview.contains("18 bytes omitted"));
        assert!(result.locator.starts_with("hsm-spill://session-1/"));
        assert_eq!(result.byte_size, 26);
        assert_eq!(
            store.get(&result.locator).as_deref(),
            Some("abcdefghijklmnopqrstuvwxyz")
        );
    }

    #[tokio::test]
    async fn head_tail_preview_never_splits_utf8() {
        let store = Arc::new(MemorySpillStore::default());
        let result = spill_tool_result(store, "session-utf8", 1, "call-utf8", "αβγδεζηθ", 7)
            .await
            .expect("spill unicode result");
        assert!(std::str::from_utf8(result.preview.as_bytes()).is_ok());
        assert!(result.preview.starts_with('α'));
        assert!(result.preview.ends_with('θ'));
    }

    #[tokio::test]
    async fn spilled_results_are_recalled_by_scoped_locator_and_verified_digest() {
        let store = Arc::new(MemorySpillStore::default());
        let spilled = spill_tool_result(
            store.clone(),
            "session-recall",
            2,
            "call-recall",
            "complete private output",
            4,
        )
        .await
        .unwrap();
        let recalled = recall_tool_result(
            store.clone(),
            "session-recall",
            &spilled.locator,
            &spilled.content_digest,
        )
        .await
        .expect("recall succeeds");
        assert_eq!(recalled, "complete private output");

        let error = recall_tool_result(
            store,
            "different-session",
            &spilled.locator,
            &spilled.content_digest,
        )
        .await
        .expect_err("cross-session recall is refused");
        assert!(matches!(error, RecallError::OutOfScope));
    }
}
