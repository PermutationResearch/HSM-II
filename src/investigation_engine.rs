//! Investigation Engine - Core engine for recursive investigation workflows
//!
//! Features:
//! - Session persistence and lifecycle management
//! - Recursive sub-agent delegation
//! - Provider-agnostic LLM abstraction
//! - Evidence chain construction

use crate::agent_core::{now, AgentLoop, AgentState, Message, ModelConfig, Role};
use crate::investigation_tools::{InvestigationToolRegistry, ToolCallRecord};
use crate::lcm::{
    recall_tools::make_recall_tools, storage::MemoryStorage, CompactionResult, LcmContext, NodeType,
};
use chrono;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::{mpsc, RwLock};
use uuid::Uuid;

/// Unique identifier for investigation sessions
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SessionId(pub Uuid);

impl SessionId {
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }
}

impl Default for SessionId {
    fn default() -> Self {
        Self::new()
    }
}

/// Investigation session with full state
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InvestigationSession {
    pub id: SessionId,
    pub title: String,
    pub description: String,
    pub status: SessionStatus,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
    pub workspace: PathBuf,

    // Investigation state
    pub datasets: Vec<DatasetInfo>,
    pub entities: Vec<EntityInfo>,
    pub findings: Vec<FindingInfo>,
    pub evidence_chains: Vec<EvidenceChainInfo>,
    pub tool_calls: Vec<ToolCallRecord>,
    pub subtasks: Vec<SubtaskInfo>,

    // LLM conversation state
    pub conversation: Vec<Message>,

    // Configuration
    pub config: InvestigationConfig,

    // Metadata
    pub metadata: HashMap<String, String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SessionStatus {
    Created,
    Active,
    Paused,
    Completed,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DatasetInfo {
    pub id: String,
    pub name: String,
    pub source: String,
    pub record_count: usize,
    pub schema: HashMap<String, String>,
    pub loaded_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EntityInfo {
    pub id: String,
    pub name: String,
    pub entity_type: String,
    pub aliases: Vec<String>,
    pub attributes: HashMap<String, serde_json::Value>,
    pub source_datasets: Vec<String>,
    pub confidence: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FindingInfo {
    pub id: String,
    pub title: String,
    pub description: String,
    pub severity: FindingSeverity,
    pub confidence: f64,
    pub evidence_ids: Vec<String>,
    pub entity_ids: Vec<String>,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FindingSeverity {
    Info,
    Low,
    Medium,
    High,
    Critical,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvidenceChainInfo {
    pub id: String,
    pub finding_id: String,
    pub description: String,
    pub steps: Vec<EvidenceStepInfo>,
    pub confidence: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvidenceStepInfo {
    pub step_number: usize,
    pub description: String,
    pub evidence_id: String,
    pub inference_rule: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubtaskInfo {
    pub id: String,
    pub parent_id: Option<String>,
    pub description: String,
    pub acceptance_criteria: Vec<String>,
    pub status: SubtaskStatus,
    pub result: Option<String>,
    pub artifacts: Vec<String>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub completed_at: Option<chrono::DateTime<chrono::Utc>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SubtaskStatus {
    Pending,
    InProgress,
    Completed,
    Failed,
    Blocked,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InvestigationConfig {
    pub max_subtask_depth: usize,
    pub max_concurrent_subtasks: usize,
    pub enable_recursive_delegation: bool,
    pub auto_save_interval_secs: u64,
    pub llm_config: ModelConfig,
}

impl Default for InvestigationConfig {
    fn default() -> Self {
        Self {
            max_subtask_depth: 3,
            max_concurrent_subtasks: 5,
            enable_recursive_delegation: true,
            auto_save_interval_secs: 60,
            llm_config: ModelConfig {
                provider: "ollama".to_string(),
                model: crate::model_config::resolve_model_from_env(
                    "hf.co/DavidAU/OpenAi-GPT-oss-20b-HERETIC-uncensored-NEO-Imatrix-gguf:IQ4_NL",
                ),
                api_url: "http://localhost:11434".to_string(),
                api_key: None,
                temperature: 0.7,
                max_tokens: 2000,
            },
        }
    }
}

impl InvestigationSession {
    pub fn new(
        title: impl Into<String>,
        description: impl Into<String>,
        workspace: PathBuf,
    ) -> Self {
        let now = chrono::Utc::now();
        Self {
            id: SessionId::new(),
            title: title.into(),
            description: description.into(),
            status: SessionStatus::Created,
            created_at: now,
            updated_at: now,
            workspace,
            datasets: Vec::new(),
            entities: Vec::new(),
            findings: Vec::new(),
            evidence_chains: Vec::new(),
            tool_calls: Vec::new(),
            subtasks: Vec::new(),
            conversation: Vec::new(),
            config: InvestigationConfig::default(),
            metadata: HashMap::new(),
        }
    }

    pub fn add_dataset(&mut self, dataset: DatasetInfo) {
        self.datasets.push(dataset);
        self.updated_at = chrono::Utc::now();
    }

    pub fn add_entity(&mut self, entity: EntityInfo) {
        self.entities.push(entity);
        self.updated_at = chrono::Utc::now();
    }

    pub fn add_finding(&mut self, finding: FindingInfo) {
        self.findings.push(finding);
        self.updated_at = chrono::Utc::now();
    }

    pub fn add_subtask(&mut self, subtask: SubtaskInfo) {
        self.subtasks.push(subtask);
        self.updated_at = chrono::Utc::now();
    }

    pub fn update_subtask_status(&mut self, subtask_id: &str, status: SubtaskStatus) {
        if let Some(subtask) = self.subtasks.iter_mut().find(|s| s.id == subtask_id) {
            subtask.status = status;
            if status == SubtaskStatus::Completed || status == SubtaskStatus::Failed {
                subtask.completed_at = Some(chrono::Utc::now());
            }
            self.updated_at = chrono::Utc::now();
        }
    }

    pub fn add_tool_call(&mut self, call: ToolCallRecord) {
        self.tool_calls.push(call);
        self.updated_at = chrono::Utc::now();
    }

    pub fn add_message(&mut self, message: Message) {
        self.conversation.push(message);
        self.updated_at = chrono::Utc::now();
    }

    pub fn set_status(&mut self, status: SessionStatus) {
        self.status = status;
        self.updated_at = chrono::Utc::now();
    }

    /// Save session to disk
    pub async fn save(&self) -> anyhow::Result<()> {
        let path = self.workspace.join(format!("session_{}.json", self.id.0));
        let json = serde_json::to_string_pretty(self)?;
        tokio::fs::write(&path, json).await?;
        Ok(())
    }

    /// Load session from disk
    pub async fn load(workspace: &Path, session_id: SessionId) -> anyhow::Result<Self> {
        let path = workspace.join(format!("session_{}.json", session_id.0));
        let json = tokio::fs::read_to_string(&path).await?;
        let session: Self = serde_json::from_str(&json)?;
        Ok(session)
    }

    /// List all saved sessions in workspace
    pub async fn list_sessions(workspace: &PathBuf) -> anyhow::Result<Vec<SessionSummary>> {
        let mut sessions = Vec::new();
        let mut entries = tokio::fs::read_dir(workspace).await?;

        while let Some(entry) = entries.next_entry().await? {
            let path = entry.path();
            if path.extension().map(|e| e == "json").unwrap_or(false) {
                if let Ok(json) = tokio::fs::read_to_string(&path).await {
                    if let Ok(session) = serde_json::from_str::<InvestigationSession>(&json) {
                        sessions.push(SessionSummary {
                            id: session.id,
                            title: session.title,
                            description: session.description,
                            status: session.status,
                            created_at: session.created_at,
                            updated_at: session.updated_at,
                            finding_count: session.findings.len(),
                        });
                    }
                }
            }
        }

        sessions.sort_by_key(|session| std::cmp::Reverse(session.updated_at));
        Ok(sessions)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionSummary {
    pub id: SessionId,
    pub title: String,
    pub description: String,
    pub status: SessionStatus,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
    pub finding_count: usize,
}

/// Investigation Engine - orchestrates investigations
pub struct InvestigationEngine {
    session: RwLock<InvestigationSession>,
    #[allow(dead_code)]
    tool_registry: InvestigationToolRegistry,
    agent_loop: AgentLoop,
    /// The loop's conversation state, shared with `agent_loop` so LCM
    /// compaction can rewrite committed history.
    state: Arc<RwLock<AgentState>>,
    /// Per-session LCM context backing the registered recall tools; the
    /// conversation is mirrored into it 1:1 by `sync_lcm_after_turn`.
    lcm: Arc<RwLock<LcmContext>>,
    /// Conversation messages already mirrored into the LCM window.
    lcm_mirrored: RwLock<usize>,
    event_sender: Option<mpsc::Sender<EngineEvent>>,
}

#[derive(Debug, Clone)]
pub enum EngineEvent {
    SessionCreated(SessionId),
    SessionLoaded(SessionId),
    SessionSaved(SessionId),
    ToolCallStarted(String, serde_json::Value),
    ToolCallCompleted(String, Result<String, String>),
    SubtaskCreated(String, String), // id, description
    SubtaskCompleted(String, SubtaskStatus),
    FindingAdded(String),   // finding_id
    EntityResolved(String), // entity_id
    DatasetLoaded(String),  // dataset_id
    Error(String),
}

impl InvestigationEngine {
    pub fn new(session: InvestigationSession) -> Self {
        let workspace = session.workspace.clone();
        let tool_registry = InvestigationToolRegistry::new(workspace.clone());
        let state = Arc::new(RwLock::new(AgentState::new()));
        // Per-session LCM: archived turns stay recallable for the whole
        // investigation. The recall tools are registered alongside the
        // investigation tools so [LCM COMPACTION] markers are resolvable.
        let lcm = Arc::new(RwLock::new(LcmContext::new_unloaded(Box::new(
            MemoryStorage::new(),
        ))));
        let mut tools = tool_registry.into_tools();
        tools.extend(make_recall_tools(Arc::clone(&lcm), None, None));
        let agent_loop = AgentLoop::new(Arc::clone(&state)).with_tools(tools);

        Self {
            session: RwLock::new(session),
            tool_registry: InvestigationToolRegistry::new(workspace),
            agent_loop,
            state,
            lcm,
            lcm_mirrored: RwLock::new(0),
            event_sender: None,
        }
    }

    pub fn with_event_sender(mut self, sender: mpsc::Sender<EngineEvent>) -> Self {
        self.event_sender = Some(sender);
        self
    }

    fn emit(&self, event: EngineEvent) {
        if let Some(sender) = &self.event_sender {
            let _ = sender.try_send(event);
        }
    }

    /// Mirror newly committed conversation messages into the per-session LCM
    /// window (1:1), drive compaction, and — when a summary is installed —
    /// rewrite the loop's history so the model sees the `[LCM COMPACTION]`
    /// pointer whose node IDs the registered recall tools resolve.
    ///
    /// Invariant: `conversation[i]` corresponds to `active_window[i]`; the
    /// pointer message inserted on compaction pairs with the pointer node
    /// the LCM injects at the window front, so the invariant survives
    /// repeated compactions.
    async fn sync_lcm_after_turn(&self) {
        {
            let state = self.state.read().await;
            let mut mirrored = self.lcm_mirrored.write().await;
            let mut lcm = self.lcm.write().await;
            for message in state.conversation.iter().skip(*mirrored) {
                let role = match message.role {
                    Role::System => "system",
                    Role::User => "user",
                    Role::Assistant => "assistant",
                    Role::Tool => "tool",
                };
                if lcm.add_message(role, &message.content).await.is_err() {
                    // Storage failure: keep history untouched and let the
                    // next turn's mirror retry (no partial bookkeeping).
                    return;
                }
                *mirrored += 1;
            }
        }
        let result = { self.lcm.write().await.maybe_compact().await };
        if let CompactionResult::Compacted {
            summarized_count,
            summary_id,
            ..
        } = result
        {
            let pointer_text = {
                let lcm = self.lcm.read().await;
                match lcm.dag.nodes.get(&summary_id).map(|node| &node.node_type) {
                    Some(NodeType::CompactionPointer { summary_text, .. }) => summary_text.clone(),
                    _ => format!(
                        "[LCM COMPACTION: {summarized_count} turn(s) archived under \
                         {summary_id}; use lcm_recall/lcm_search to retrieve]"
                    ),
                }
            };
            let mut state = self.state.write().await;
            let drained = summarized_count.min(state.conversation.len());
            state.conversation.drain(0..drained);
            state.conversation.insert(0, Message::system(pointer_text));
            *self.lcm_mirrored.write().await = state.conversation.len();
        }
    }

    /// Start a new investigation query
    pub async fn investigate(&self, query: &str) -> anyhow::Result<String> {
        // Set session active
        {
            let mut session = self.session.write().await;
            session.set_status(SessionStatus::Active);
            session.add_message(Message {
                role: Role::User,
                content: query.to_string(),
                tool_calls: None,
                tool_call_id: None,
                attachments: Vec::new(),
                timestamp: now(),
                cache_control: None,
            });
        }

        // Run agent loop
        let user_message = Message {
            role: Role::User,
            content: query.to_string(),
            tool_calls: None,
            tool_call_id: None,
            attachments: Vec::new(),
            timestamp: chrono::Utc::now().timestamp() as u64,
            cache_control: None,
        };

        let config = {
            let session = self.session.read().await;
            session.config.llm_config.clone()
        };

        match self.agent_loop.run(user_message, &config).await {
            Ok(_) => {
                // Mirror the committed turn into the LCM window and let the
                // deferred compaction lane run (markers become recallable).
                self.sync_lcm_after_turn().await;
                // Get final response from conversation
                let session = self.session.read().await;
                let response = session
                    .conversation
                    .last()
                    .map(|m| m.content.clone())
                    .unwrap_or_else(|| "Investigation completed".to_string());

                self.emit(EngineEvent::SessionSaved(session.id));
                Ok(response)
            }
            Err(e) => {
                self.emit(EngineEvent::Error(e.to_string()));
                Err(anyhow::anyhow!("Investigation failed: {}", e))
            }
        }
    }

    /// Delegate a subtask for recursive investigation
    pub async fn delegate_subtask(
        &self,
        description: &str,
        acceptance_criteria: Vec<String>,
        parent_id: Option<String>,
    ) -> anyhow::Result<String> {
        let subtask_id = Uuid::new_v4().to_string();

        let subtask = SubtaskInfo {
            id: subtask_id.clone(),
            parent_id,
            description: description.to_string(),
            acceptance_criteria,
            status: SubtaskStatus::Pending,
            result: None,
            artifacts: Vec::new(),
            created_at: chrono::Utc::now(),
            completed_at: None,
        };

        {
            let mut session = self.session.write().await;
            session.add_subtask(subtask);
        }

        self.emit(EngineEvent::SubtaskCreated(
            subtask_id.clone(),
            description.to_string(),
        ));

        // In recursive mode, spawn a sub-investigation
        // For now, mark as completed with placeholder
        {
            let mut session = self.session.write().await;
            session.update_subtask_status(&subtask_id, SubtaskStatus::Completed);
        }

        self.emit(EngineEvent::SubtaskCompleted(
            subtask_id.clone(),
            SubtaskStatus::Completed,
        ));

        Ok(format!("Subtask {} completed", subtask_id))
    }

    /// Save current session state
    pub async fn save(&self) -> anyhow::Result<()> {
        let session = self.session.read().await;
        let id = session.id;
        session.save().await?;
        self.emit(EngineEvent::SessionSaved(id));
        Ok(())
    }

    /// Get session summary
    pub async fn get_summary(&self) -> InvestigationSummary {
        let session = self.session.read().await;
        InvestigationSummary {
            id: session.id,
            title: session.title.clone(),
            status: session.status,
            dataset_count: session.datasets.len(),
            entity_count: session.entities.len(),
            finding_count: session.findings.len(),
            subtask_count: session.subtasks.len(),
            completed_subtasks: session
                .subtasks
                .iter()
                .filter(|s| matches!(s.status, SubtaskStatus::Completed))
                .count(),
        }
    }

    /// Get full session state (for debugging/inspection)
    pub async fn get_session(&self) -> InvestigationSession {
        self.session.read().await.clone()
    }
}

#[derive(Debug, Clone)]
pub struct InvestigationSummary {
    pub id: SessionId,
    pub title: String,
    pub status: SessionStatus,
    pub dataset_count: usize,
    pub entity_count: usize,
    pub finding_count: usize,
    pub subtask_count: usize,
    pub completed_subtasks: usize,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn engine() -> InvestigationEngine {
        InvestigationEngine::new(InvestigationSession::new(
            "test",
            "recall tool registration",
            PathBuf::from("/tmp/investigation-test"),
        ))
    }

    #[tokio::test]
    async fn engine_registers_lcm_recall_tools() {
        let engine = engine();
        let names = engine.agent_loop.tool_names();
        assert!(names.contains(&"lcm_recall".to_string()), "{names:?}");
        assert!(names.contains(&"lcm_search".to_string()), "{names:?}");
        // No pool is wired: model-facing trace recall stays absent.
        assert!(!names.contains(&"trace_recall".to_string()), "{names:?}");
        // Investigation tools still registered alongside.
        assert!(names.len() > 2, "{names:?}");
    }

    #[tokio::test]
    async fn sync_lcm_compacts_and_rewrites_loop_history() {
        let engine = engine();
        {
            let mut lcm = engine.lcm.write().await;
            lcm.config.soft_threshold_percent = 0.0;
            lcm.config.hard_threshold_percent = 1000.0;
            lcm.config.keep_recent_count = 2;
        }
        {
            let mut state = engine.state.write().await;
            // The window needs inventoriable evidence: a markerless window
            // is refused by the semantic-quality gate by design.
            state
                .conversation
                .push(Message::user("Objective: map the retention pipeline"));
            for index in 1..5 {
                state
                    .conversation
                    .push(Message::user(format!("question {index}")));
            }
        }
        // First sync mirrors and plans the deferred candidate — no rewrite.
        engine.sync_lcm_after_turn().await;
        assert_eq!(engine.state.read().await.conversation.len(), 5);
        {
            let mut state = engine.state.write().await;
            state.conversation.push(Message::assistant("working"));
            state.conversation.push(Message::assistant("done"));
        }
        // Second sync observes two model steps, validates, and installs.
        engine.sync_lcm_after_turn().await;
        let state = engine.state.read().await;
        let first = &state.conversation[0];
        assert!(matches!(first.role, Role::System));
        assert!(
            first.content.contains("[LCM COMPACTION:"),
            "history must carry the pointer marker, got: {}",
            first.content
        );
        assert!(first.content.contains("lcm_recall"));
        // 1:1 invariant between the loop history and the LCM window holds.
        let lcm = engine.lcm.read().await;
        assert_eq!(state.conversation.len(), lcm.active_window.len());
        assert_eq!(*engine.lcm_mirrored.read().await, state.conversation.len());
        // Archived originals stay recallable through the DAG.
        assert!(lcm.dag.nodes.values().any(
            |node| matches!(&node.node_type, NodeType::Message { content, .. }
                if content == "Objective: map the retention pipeline")
        ));
    }
}
