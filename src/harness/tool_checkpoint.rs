//! JSONL checkpoints for tool steps and execution-state snapshots.
//!
//! - `append_tool_checkpoint`: append one tool call record
//! - `save_execution_checkpoint`: snapshot full execution state for restore

use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::AsyncWriteExt;

/// Append one JSON object as a line (async, creates parent dirs).
pub async fn append_tool_checkpoint(dir: impl AsRef<Path>, row: &Value) -> std::io::Result<()> {
    let dir = dir.as_ref();
    tokio::fs::create_dir_all(dir).await?;
    let path = dir.join("tool_calls.jsonl");
    let mut f = tokio::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .await?;
    let line = serde_json::to_string(row)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()))?;
    f.write_all(line.as_bytes()).await?;
    f.write_all(b"\n").await?;
    f.flush().await?;
    Ok(())
}

/// A snapshot of execution state that can be saved and restored.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ExecutionCheckpoint {
    /// Unique checkpoint ID
    pub id: String,
    /// Unix timestamp (millis)
    pub timestamp_ms: u64,
    /// Agent/task identifier
    pub agent_id: Option<String>,
    /// Current task key
    pub task_key: Option<String>,
    /// Sandbox mode at checkpoint time
    pub sandbox_mode: String,
    /// Files modified since last checkpoint
    pub modified_files: Vec<String>,
    /// Tool calls since last checkpoint
    pub tool_calls: Vec<Value>,
    /// Arbitrary state payload
    pub state: Value,
}

/// Save an execution checkpoint to disk.
pub async fn save_execution_checkpoint(
    dir: impl AsRef<Path>,
    checkpoint: &ExecutionCheckpoint,
) -> std::io::Result<()> {
    let dir = dir.as_ref();
    tokio::fs::create_dir_all(dir).await?;
    let path = dir.join(format!("checkpoint_{}.json", checkpoint.id));
    let json = serde_json::to_string_pretty(checkpoint)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()))?;
    tokio::fs::write(&path, json).await?;
    Ok(())
}

/// Load the most recent execution checkpoint from a directory.
pub async fn load_latest_checkpoint(
    dir: impl AsRef<Path>,
) -> std::io::Result<Option<ExecutionCheckpoint>> {
    let dir = dir.as_ref();
    let mut entries = tokio::fs::read_dir(dir).await?;
    let mut checkpoints: Vec<ExecutionCheckpoint> = Vec::new();
    while let Some(entry) = entries.next_entry().await? {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with("checkpoint_") && name.ends_with(".json") {
            let json = tokio::fs::read_to_string(entry.path()).await?;
            let checkpoint: ExecutionCheckpoint = serde_json::from_str(&json)
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()))?;
            checkpoints.push(checkpoint);
        }
    }
    Ok(checkpoints
        .into_iter()
        .max_by_key(|checkpoint| checkpoint.timestamp_ms))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn load_latest_checkpoint_uses_checkpoint_timestamp_not_filename() {
        let dir = tempfile::tempdir().expect("tempdir");
        let old_checkpoint = ExecutionCheckpoint {
            id: "z-old".into(),
            timestamp_ms: 10,
            agent_id: Some("agent".into()),
            task_key: Some("task".into()),
            sandbox_mode: "workspace".into(),
            modified_files: vec!["old.txt".into()],
            tool_calls: vec![],
            state: json!({"version": "old"}),
        };
        let new_checkpoint = ExecutionCheckpoint {
            id: "a-new".into(),
            timestamp_ms: 20,
            agent_id: Some("agent".into()),
            task_key: Some("task".into()),
            sandbox_mode: "workspace".into(),
            modified_files: vec!["new.txt".into()],
            tool_calls: vec![],
            state: json!({"version": "new"}),
        };

        save_execution_checkpoint(dir.path(), &old_checkpoint)
            .await
            .expect("save old");
        save_execution_checkpoint(dir.path(), &new_checkpoint)
            .await
            .expect("save new");

        let loaded = load_latest_checkpoint(dir.path())
            .await
            .expect("load")
            .expect("checkpoint");
        assert_eq!(loaded.id, "a-new");
        assert_eq!(loaded.modified_files, vec!["new.txt"]);
    }
}
