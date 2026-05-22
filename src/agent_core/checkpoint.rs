//! Checkpoint store for agent run persistence and resume.

use super::AgentState;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::RwLock;

/// Persists and retrieves agent state keyed by run_id.
#[async_trait::async_trait]
pub trait CheckpointStore: Send + Sync {
    async fn save(&self, run_id: &str, state: &AgentState) -> Result<(), String>;
    async fn load(&self, run_id: &str) -> Result<Option<AgentState>, String>;
    async fn delete(&self, run_id: &str) -> Result<(), String>;
}

/// In-memory checkpoint store backed by a tokio RwLock.
pub struct InMemoryCheckpointStore {
    data: Arc<RwLock<HashMap<String, AgentState>>>,
}

impl InMemoryCheckpointStore {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            data: Arc::new(RwLock::new(HashMap::new())),
        })
    }
}

impl Default for InMemoryCheckpointStore {
    fn default() -> Self {
        Self {
            data: Arc::new(RwLock::new(HashMap::new())),
        }
    }
}

#[async_trait::async_trait]
impl CheckpointStore for InMemoryCheckpointStore {
    async fn save(&self, run_id: &str, state: &AgentState) -> Result<(), String> {
        self.data
            .write()
            .await
            .insert(run_id.to_string(), state.clone());
        Ok(())
    }

    async fn load(&self, run_id: &str) -> Result<Option<AgentState>, String> {
        Ok(self.data.read().await.get(run_id).cloned())
    }

    async fn delete(&self, run_id: &str) -> Result<(), String> {
        self.data.write().await.remove(run_id);
        Ok(())
    }
}
