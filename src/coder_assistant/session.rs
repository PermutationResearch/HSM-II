//! Session Management for Coder Assistant
//!
//! Handles session persistence, loading, and event tracking

use super::*;
use crate::company_os::dialogue_migration::{self, DialogueRead};
use hsm_core::CompanyId;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

type SessionListener = Box<dyn Fn(&SessionEvent) + Send + Sync>;
const MAX_SESSION_JSON_BYTES: u64 = 4 * 1024 * 1024;
const MAX_CONTEXT_SUMMARY_BYTES: u64 = 512 * 1024;

/// Fixed tenant scope for personal coder sessions, which have no Company OS
/// tenant of their own. Durable dialogue sidecars still require a company
/// identity, so they are scoped under this documented constant.
const PERSONAL_CODER_COMPANY: uuid::Uuid =
    uuid::Uuid::from_u128(0xC0DE_55E5_5170_4A6E_9E1D_0000_0000_0001);

/// Operator-visible state of a session's durable dialogue sidecar.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum DialogueSidecarState {
    /// The migrated store verified and matches the legacy session content.
    Verified { event_count: usize },
    /// The legacy JSON remains authoritative; the store is absent, stale,
    /// diverged, or unreadable. The reason is explicit, never silent.
    Degraded { reason: String },
}

/// Session metadata
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Session {
    pub id: String,
    pub name: String,
    pub created_at: u64,
    pub updated_at: u64,
    pub messages: Vec<Message>,
    pub provider_config: ProviderConfig,
    pub context_files: Vec<String>,
    pub metadata: HashMap<String, String>,
}

impl Session {
    pub fn new(name: impl Into<String>) -> Self {
        let id = uuid::Uuid::new_v4().to_string();
        let now = super::now();

        Self {
            id,
            name: name.into(),
            created_at: now,
            updated_at: now,
            messages: Vec::new(),
            provider_config: ProviderConfig::default(),
            context_files: Vec::new(),
            metadata: HashMap::new(),
        }
    }

    pub fn with_provider(mut self, config: ProviderConfig) -> Self {
        self.provider_config = config;
        self
    }

    pub fn add_message(&mut self, message: Message) {
        self.messages.push(message);
        self.updated_at = super::now();
    }

    pub fn add_context_file(&mut self, path: impl Into<String>) {
        self.context_files.push(path.into());
        self.updated_at = super::now();
    }

    pub fn set_metadata(&mut self, key: impl Into<String>, value: impl Into<String>) {
        self.metadata.insert(key.into(), value.into());
        self.updated_at = super::now();
    }

    /// Get last n messages
    pub fn last_messages(&self, n: usize) -> &[Message] {
        let start = self.messages.len().saturating_sub(n);
        &self.messages[start..]
    }

    /// Clear messages except system
    pub fn clear(&mut self) {
        let system_msgs: Vec<Message> = self
            .messages
            .iter()
            .filter(|m| m.role == MessageRole::System)
            .cloned()
            .collect();
        self.messages = system_msgs;
        self.updated_at = super::now();
    }

    /// Export to JSON
    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }

    /// Import from JSON
    pub fn from_json(json: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(json)
    }
}

/// Session event for event tracking
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum SessionEvent {
    SessionCreated {
        session_id: String,
        name: String,
    },
    MessageAdded {
        session_id: String,
        message_index: usize,
    },
    ContextFileAdded {
        session_id: String,
        path: String,
    },
    SessionSaved {
        session_id: String,
        path: String,
    },
    SessionLoaded {
        session_id: String,
        path: String,
    },
    SessionCleared {
        session_id: String,
    },
    /// The durable dialogue sidecar verified against the legacy session.
    DialogueStoreVerified {
        session_id: String,
        event_count: usize,
    },
    /// The durable dialogue sidecar is unusable; legacy JSON is authoritative.
    DialogueStoreDegraded {
        session_id: String,
        reason: String,
    },
}

/// Session manager
pub struct SessionManager {
    sessions: HashMap<String, Session>,
    current_session_id: Option<String>,
    storage_dir: PathBuf,
    event_listeners: Vec<SessionListener>,
    company_id: CompanyId,
    dialogue_state: HashMap<String, DialogueSidecarState>,
}

impl SessionManager {
    pub fn new(storage_dir: impl AsRef<Path>) -> Self {
        let storage_dir = storage_dir.as_ref().to_path_buf();
        std::fs::create_dir_all(&storage_dir).ok();

        Self {
            sessions: HashMap::new(),
            current_session_id: None,
            storage_dir,
            event_listeners: Vec::new(),
            company_id: CompanyId::new(PERSONAL_CODER_COMPANY),
            dialogue_state: HashMap::new(),
        }
    }

    /// Scope dialogue sidecars under a real Company OS tenant instead of the
    /// personal-coder default.
    pub fn with_company_id(mut self, company_id: CompanyId) -> Self {
        self.company_id = company_id;
        self
    }

    /// Operator-visible dialogue sidecar state recorded by the last
    /// load/save of this session, if any.
    pub fn dialogue_sidecar_state(&self, session_id: &str) -> Option<&DialogueSidecarState> {
        self.dialogue_state.get(session_id)
    }

    /// Create a new session
    pub fn create_session(&mut self, name: impl Into<String>) -> &mut Session {
        let session = Session::new(name);
        let id = session.id.clone();

        self.emit_event(SessionEvent::SessionCreated {
            session_id: id.clone(),
            name: session.name.clone(),
        });

        self.sessions.insert(id.clone(), session);
        self.current_session_id = Some(id.clone());
        self.sessions.get_mut(&id).unwrap()
    }

    /// Get current session
    pub fn current_session(&self) -> Option<&Session> {
        self.current_session_id
            .as_ref()
            .and_then(|id| self.sessions.get(id))
    }

    /// Get current session (mutable)
    pub fn current_session_mut(&mut self) -> Option<&mut Session> {
        self.current_session_id
            .as_ref()
            .and_then(|id| self.sessions.get_mut(id))
    }

    /// Switch to a different session
    pub fn switch_session(&mut self, session_id: &str) -> bool {
        if self.sessions.contains_key(session_id) {
            self.current_session_id = Some(session_id.to_string());
            true
        } else {
            false
        }
    }

    /// Get session by ID
    pub fn get(&self, session_id: &str) -> Option<&Session> {
        self.sessions.get(session_id)
    }

    /// Get session by ID (mutable)
    pub fn get_mut(&mut self, session_id: &str) -> Option<&mut Session> {
        self.sessions.get_mut(session_id)
    }

    /// List all sessions
    pub fn list(&self) -> Vec<&Session> {
        self.sessions.values().collect()
    }

    /// Delete a session
    pub fn delete(&mut self, session_id: &str) -> bool {
        if safe_session_id(session_id).is_none() {
            return false;
        }
        if self.sessions.contains_key(session_id) {
            // Delete from disk too, including the dialogue sidecar. Missing
            // files are expected (nothing was ever saved); other failures
            // keep the in-memory entry intact and return false so callers do
            // not believe the durable session was removed.
            let path = self.session_file_path(session_id);
            if let Err(error) = std::fs::remove_file(&path) {
                if error.kind() != std::io::ErrorKind::NotFound {
                    tracing::warn!(
                        "failed to remove session file {}: {}",
                        path.display(),
                        error
                    );
                    return false;
                }
            }
            let store_dir = self.dialogue_store_dir(session_id);
            if let Err(error) = std::fs::remove_dir_all(&store_dir) {
                if error.kind() != std::io::ErrorKind::NotFound {
                    tracing::warn!(
                        "failed to remove dialogue sidecar {}: {}",
                        store_dir.display(),
                        error
                    );
                    return false;
                }
            }
            self.sessions.remove(session_id);
            self.dialogue_state.remove(session_id);

            if self.current_session_id.as_deref() == Some(session_id) {
                self.current_session_id = None;
            }
            true
        } else {
            false
        }
    }

    /// Save session to disk.
    ///
    /// The legacy JSON write is authoritative and must succeed. Afterwards the
    /// durable dialogue sidecar is re-snapshotted and verified; a sidecar
    /// failure does not fail the save — it is recorded and emitted as an
    /// explicit degraded state, and the legacy JSON remains the fallback
    /// source of truth (Task 8 dual-read contract).
    pub fn save(&mut self, session_id: &str) -> Result<(), SessionError> {
        if safe_session_id(session_id).is_none() {
            return Err(SessionError::InvalidSessionId);
        }
        let session = self
            .sessions
            .get(session_id)
            .ok_or(SessionError::SessionNotFound)?;

        let path = self.session_file_path(session_id);
        let json = session
            .to_json()
            .map_err(|e| SessionError::SerializationError(e.to_string()))?;

        // Write to a temp file and rename over the real path so a crash
        // mid-write leaves the previous session file intact instead of
        // corrupting the file this method's own doc comment calls
        // authoritative (mirrors the api_keys.json persist pattern in
        // auth.rs). The temp file's permissions are hardened before the
        // rename so provider_config.api_key is never briefly world/group
        // readable at the final path (mirrors credential_vault.rs's salt
        // file hardening).
        let tmp_path = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let write_result = (|| -> std::io::Result<()> {
            let mut tmp_file = options.open(&tmp_path)?;
            use std::io::Write;
            tmp_file.write_all(json.as_bytes())?;
            tmp_file.sync_all()?;
            drop(tmp_file);
            std::fs::rename(&tmp_path, &path)
        })();
        if let Err(error) = write_result {
            if let Err(cleanup_error) = std::fs::remove_file(&tmp_path) {
                if cleanup_error.kind() != std::io::ErrorKind::NotFound {
                    tracing::warn!(
                        "failed to remove temporary session file {}: {}",
                        tmp_path.display(),
                        cleanup_error
                    );
                }
            }
            return Err(SessionError::IoError(error.to_string()));
        }

        let store_dir = self.dialogue_store_dir(session_id);
        let state = match dialogue_migration::refresh_store(session, self.company_id, &store_dir) {
            Ok(receipt) => DialogueSidecarState::Verified {
                event_count: receipt.migrated_event_count,
            },
            Err(error) => DialogueSidecarState::Degraded {
                reason: format!("sidecar refresh failed: {error}"),
            },
        };
        self.record_dialogue_state(session_id, state);

        self.emit_event(SessionEvent::SessionSaved {
            session_id: session_id.to_string(),
            path: path.to_string_lossy().to_string(),
        });

        Ok(())
    }

    /// Load session from disk
    pub fn load(&mut self, session_id: &str) -> Result<&mut Session, SessionError> {
        if safe_session_id(session_id).is_none() {
            return Err(SessionError::InvalidSessionId);
        }
        let path = self.session_file_path(session_id);
        let json = read_text_file_limited(&path, MAX_SESSION_JSON_BYTES)
            .map_err(|e| SessionError::IoError(e.to_string()))?;

        let session = Session::from_json(&json)
            .map_err(|e| SessionError::SerializationError(e.to_string()))?;
        if session.id != session_id {
            return Err(SessionError::SerializationError(format!(
                "session id mismatch: file requested {session_id}, payload contains {}",
                session.id
            )));
        }

        let id = session.id.clone();

        // Dual-read: check whether the durable dialogue sidecar verifies
        // against the legacy content just loaded. The legacy JSON is what the
        // caller receives either way; the sidecar state is recorded so a
        // degraded store is operator-visible instead of silent.
        let store_dir = self.dialogue_store_dir(&id);
        let state = match dialogue_migration::load_verified_for_session(&session, &store_dir) {
            DialogueRead::Store(store) => DialogueSidecarState::Verified {
                event_count: store.event_count(),
            },
            DialogueRead::LegacyFallback { degraded_reason } => DialogueSidecarState::Degraded {
                reason: degraded_reason,
            },
        };

        self.sessions.insert(id.clone(), session);
        self.record_dialogue_state(&id, state);

        self.emit_event(SessionEvent::SessionLoaded {
            session_id: id.clone(),
            path: path.to_string_lossy().to_string(),
        });

        Ok(self.sessions.get_mut(&id).unwrap())
    }

    /// Load all sessions from disk
    pub fn load_all(&mut self) -> Result<Vec<&Session>, SessionError> {
        let session_ids: Vec<String> = std::fs::read_dir(&self.storage_dir)
            .map_err(|e| SessionError::IoError(e.to_string()))?
            .filter_map(|e| e.ok())
            .filter(|e| {
                e.path()
                    .extension()
                    .map(|ext| ext == "json")
                    .unwrap_or(false)
            })
            .filter_map(|e| {
                e.path()
                    .file_stem()
                    .map(|s| s.to_string_lossy().to_string())
            })
            .collect();

        for session_id in session_ids {
            // Best-effort: a corrupted or oversized session file must not
            // fail the whole listing, but skipping it silently hid real
            // damage from operators, so log the reason it was skipped.
            if let Err(error) = self.load(&session_id) {
                tracing::warn!(
                    "skipping session {} during load_all: {}",
                    session_id,
                    error
                );
            }
        }

        Ok(self.sessions.values().collect())
    }

    /// Save all sessions
    pub fn save_all(&mut self) -> Result<(), SessionError> {
        let session_ids: Vec<String> = self.sessions.keys().cloned().collect();
        for session_id in session_ids {
            self.save(&session_id)?;
        }
        Ok(())
    }

    /// Add event listener
    pub fn on_event<F>(&mut self, callback: F)
    where
        F: Fn(&SessionEvent) + Send + Sync + 'static,
    {
        self.event_listeners.push(Box::new(callback));
    }

    fn emit_event(&self, event: SessionEvent) {
        for listener in &self.event_listeners {
            listener(&event);
        }
    }

    fn session_file_path(&self, session_id: &str) -> PathBuf {
        self.storage_dir.join(format!("{}.json", session_id))
    }

    fn dialogue_store_dir(&self, session_id: &str) -> PathBuf {
        self.storage_dir.join(format!("{}.dialogue", session_id))
    }

    fn record_dialogue_state(&mut self, session_id: &str, state: DialogueSidecarState) {
        match &state {
            DialogueSidecarState::Verified { event_count } => {
                self.emit_event(SessionEvent::DialogueStoreVerified {
                    session_id: session_id.to_string(),
                    event_count: *event_count,
                });
            }
            DialogueSidecarState::Degraded { reason } => {
                self.emit_event(SessionEvent::DialogueStoreDegraded {
                    session_id: session_id.to_string(),
                    reason: reason.clone(),
                });
            }
        }
        self.dialogue_state.insert(session_id.to_string(), state);
    }
}

fn safe_session_id(session_id: &str) -> Option<&str> {
    let ok = !session_id.is_empty()
        && session_id.len() <= 80
        && session_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    ok.then_some(session_id)
}

fn read_text_file_limited(path: &Path, max_bytes: u64) -> std::io::Result<String> {
    let meta = std::fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("{} is not a regular file", path.display()),
        ));
    }
    if meta.len() > max_bytes {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("{} exceeds {max_bytes} bytes", path.display()),
        ));
    }
    std::fs::read_to_string(path)
}

impl Default for SessionManager {
    fn default() -> Self {
        Self::new("./sessions")
    }
}

/// Session error types
#[derive(Debug, Clone)]
pub enum SessionError {
    SessionNotFound,
    InvalidSessionId,
    SerializationError(String),
    IoError(String),
}

impl std::fmt::Display for SessionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SessionError::SessionNotFound => write!(f, "Session not found"),
            SessionError::InvalidSessionId => write!(f, "Invalid session id"),
            SessionError::SerializationError(msg) => write!(f, "Serialization error: {}", msg),
            SessionError::IoError(msg) => write!(f, "IO error: {}", msg),
        }
    }
}

impl std::error::Error for SessionError {}

/// Project context file
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProjectContext {
    pub name: String,
    pub description: String,
    pub root_dir: String,
    pub include_patterns: Vec<String>,
    pub exclude_patterns: Vec<String>,
    pub file_summaries: HashMap<String, String>,
}

impl ProjectContext {
    pub fn new(name: impl Into<String>, root_dir: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            description: String::new(),
            root_dir: root_dir.into(),
            include_patterns: vec!["*.rs".to_string(), "*.md".to_string()],
            exclude_patterns: vec!["target/".to_string(), ".git/".to_string()],
            file_summaries: HashMap::new(),
        }
    }

    pub fn load_from_dir(dir: impl AsRef<Path>) -> Result<Self, std::io::Error> {
        let dir = dir.as_ref();
        let name = dir
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("project")
            .to_string();

        Ok(Self::new(name, dir.to_string_lossy().to_string()))
    }

    pub fn build_index(&mut self) -> Result<(), std::io::Error> {
        self.file_summaries.clear();
        self.scan_directory(&self.root_dir.clone())
    }

    fn scan_directory(&mut self, dir: &str) -> Result<(), std::io::Error> {
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            let path_str = path.to_string_lossy().to_string();

            // Check exclude patterns
            if self.exclude_patterns.iter().any(|p| path_str.contains(p)) {
                continue;
            }

            if path.is_dir() {
                self.scan_directory(&path_str)?;
            } else if path.is_file() {
                // Check include patterns
                if self.include_patterns.iter().any(|p| {
                    if path.extension().is_some() {
                        path_str.ends_with(&p[1..]) // Remove *
                    } else {
                        false
                    }
                }) {
                    // Generate simple summary
                    if let Ok(content) = read_text_file_limited(&path, MAX_CONTEXT_SUMMARY_BYTES) {
                        let lines: Vec<&str> = content.lines().take(10).collect();
                        let summary = lines.join("\n");
                        self.file_summaries.insert(path_str, summary);
                    }
                }
            }
        }
        Ok(())
    }

    pub fn to_prompt(&self) -> String {
        let mut prompt = format!("Project: {}\n", self.name);
        prompt.push_str(&format!("Description: {}\n", self.description));
        prompt.push_str(&format!("Root: {}\n\n", self.root_dir));

        prompt.push_str("Key files:\n");
        for (path, summary) in &self.file_summaries {
            prompt.push_str(&format!(
                "- {}: {}\n",
                path,
                crate::text_boundary::prefix(summary, 100)
            ));
        }

        prompt
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session_with_secret(manager: &mut SessionManager) -> String {
        let session = manager.create_session("dual-read");
        session.provider_config.api_key = Some("sk-wiring-secret".to_string());
        session.add_message(Message {
            role: MessageRole::User,
            content: "hello".to_string(),
            tool_calls: None,
            tool_results: None,
            timestamp: 1,
        });
        session.add_message(Message {
            role: MessageRole::Assistant,
            content: "hi".to_string(),
            tool_calls: None,
            tool_results: None,
            timestamp: 2,
        });
        session.id.clone()
    }

    #[test]
    fn save_creates_verified_sidecar_and_never_persists_api_key() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut manager = SessionManager::new(dir.path());
        let id = session_with_secret(&mut manager);

        manager.save(&id).expect("save");
        assert_eq!(
            manager.dialogue_sidecar_state(&id),
            // header + user + assistant
            Some(&DialogueSidecarState::Verified { event_count: 3 })
        );

        // The secret may live in the legacy JSON (existing behavior) but must
        // never reach any persisted sidecar byte.
        let store_dir = dir.path().join(format!("{id}.dialogue"));
        assert!(store_dir.is_dir());
        for entry in std::fs::read_dir(&store_dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_file() {
                let raw = std::fs::read_to_string(&path).unwrap_or_default();
                assert!(
                    !raw.contains("sk-wiring-secret"),
                    "api_key leaked into {}",
                    path.display()
                );
            }
        }
    }

    #[test]
    fn load_reports_verified_state_and_resave_refreshes_snapshot() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut manager = SessionManager::new(dir.path());
        let id = session_with_secret(&mut manager);
        manager.save(&id).expect("save");

        // Fresh manager: dual-read verifies the sidecar on load.
        let mut fresh = SessionManager::new(dir.path());
        fresh.load(&id).expect("load");
        assert_eq!(
            fresh.dialogue_sidecar_state(&id),
            Some(&DialogueSidecarState::Verified { event_count: 3 })
        );

        // New message + save re-snapshots and re-verifies.
        fresh.get_mut(&id).unwrap().add_message(Message {
            role: MessageRole::User,
            content: "again".to_string(),
            tool_calls: None,
            tool_results: None,
            timestamp: 3,
        });
        fresh.save(&id).expect("resave");
        assert_eq!(
            fresh.dialogue_sidecar_state(&id),
            Some(&DialogueSidecarState::Verified { event_count: 4 })
        );
    }

    #[test]
    fn load_degrades_explicitly_when_legacy_diverges_from_receipt() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut manager = SessionManager::new(dir.path());
        let id = session_with_secret(&mut manager);
        manager.save(&id).expect("save");

        // Mutate the legacy JSON behind the receipt's back.
        let path = dir.path().join(format!("{id}.json"));
        let mut session = Session::from_json(&std::fs::read_to_string(&path).unwrap()).unwrap();
        session.messages[0].content = "tampered".to_string();
        std::fs::write(&path, session.to_json().unwrap()).unwrap();

        let mut fresh = SessionManager::new(dir.path());
        fresh.load(&id).expect("legacy load still works");
        match fresh.dialogue_sidecar_state(&id) {
            Some(DialogueSidecarState::Degraded { reason }) => {
                assert!(reason.contains("diverged"), "{reason}");
            }
            other => panic!("expected degraded sidecar, got {other:?}"),
        }
    }

    #[test]
    fn load_degrades_explicitly_when_no_sidecar_exists() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut manager = SessionManager::new(dir.path());
        let id = session_with_secret(&mut manager);
        manager.save(&id).expect("save");
        // Remove the sidecar entirely: pre-migration legacy sessions look
        // exactly like this and must be visible as degraded, not silent.
        std::fs::remove_dir_all(dir.path().join(format!("{id}.dialogue"))).unwrap();

        let mut fresh = SessionManager::new(dir.path());
        fresh.load(&id).expect("legacy load still works");
        match fresh.dialogue_sidecar_state(&id) {
            Some(DialogueSidecarState::Degraded { reason }) => {
                assert!(reason.contains("no migration receipt"), "{reason}");
            }
            other => panic!("expected degraded sidecar, got {other:?}"),
        }
    }

    #[test]
    fn load_degrades_when_sidecar_segment_is_corrupted() {
        // Dual-read acceptance: a byte-corrupted sidecar must surface as
        // Degraded through the production load() path, with the legacy JSON
        // still loading — never a silent truncated thread.
        let dir = tempfile::tempdir().expect("tempdir");
        let mut manager = SessionManager::new(dir.path());
        let id = session_with_secret(&mut manager);
        manager.save(&id).expect("save");

        let store_dir = dir.path().join(format!("{id}.dialogue"));
        let mut corrupted = false;
        for entry in std::fs::read_dir(&store_dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().map(|e| e == "ndjson").unwrap_or(false) {
                std::fs::write(&path, b"\x00garbled not-ndjson frame\x01").unwrap();
                corrupted = true;
            }
        }
        assert!(corrupted, "expected a sidecar segment to corrupt");

        let mut fresh = SessionManager::new(dir.path());
        fresh
            .load(&id)
            .expect("legacy load still works despite corrupt sidecar");
        match fresh.dialogue_sidecar_state(&id) {
            Some(DialogueSidecarState::Degraded { reason }) => {
                assert!(!reason.is_empty(), "degrade must carry a reason");
            }
            other => panic!("expected degraded sidecar on corruption, got {other:?}"),
        }
    }

    #[test]
    fn delete_removes_dialogue_sidecar() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut manager = SessionManager::new(dir.path());
        let id = session_with_secret(&mut manager);
        manager.save(&id).expect("save");
        let store_dir = dir.path().join(format!("{id}.dialogue"));
        assert!(store_dir.is_dir());

        assert!(manager.delete(&id));
        assert!(!store_dir.exists());
        assert!(manager.dialogue_sidecar_state(&id).is_none());
    }

    #[test]
    fn session_manager_rejects_path_like_session_ids() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut manager = SessionManager::new(dir.path());

        assert!(matches!(
            manager.load("../escape"),
            Err(SessionError::InvalidSessionId)
        ));
        assert!(matches!(
            manager.save("../escape"),
            Err(SessionError::InvalidSessionId)
        ));
        assert!(!manager.delete("../escape"));
    }

    #[test]
    fn session_load_rejects_payload_id_mismatch() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut manager = SessionManager::new(dir.path());
        let payload = Session::new("mismatch")
            .to_json()
            .expect("serialize session");
        std::fs::write(dir.path().join("expected.json"), payload).expect("write session");

        assert!(matches!(
            manager.load("expected"),
            Err(SessionError::SerializationError(msg)) if msg.contains("session id mismatch")
        ));
    }
}
