//! Native ACP observation storage and recall wiring.

use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use hsm_agent_transport::{RecallStore, SpillStore};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

/// Durable native results share the caller-owned journal's lifecycle. Never
/// derive this path from the workspace: restart and handoff keep the journal
/// authority, even when the checkout is replaced.
#[derive(Clone)]
pub(crate) struct FileSpillStore {
    directory: PathBuf,
}

impl FileSpillStore {
    pub(crate) fn artifact_directory(journal: &Path) -> PathBuf {
        let mut path = journal.as_os_str().to_owned();
        path.push(".tool-results");
        PathBuf::from(path)
    }

    pub(crate) fn beside_journal(journal: &Path) -> Result<Self, String> {
        let directory = Self::artifact_directory(journal);
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        match builder.create(&directory) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(format!("native result directory creation failed: {error}")),
        }
        private_metadata(&directory, true)?;
        Ok(Self { directory })
    }

    fn result_path(&self, locator: &str) -> PathBuf {
        self.directory
            .join(format!("{:x}.json", Sha256::digest(locator.as_bytes())))
    }

    fn read_record(&self, locator: &str) -> Result<Option<Value>, String> {
        private_metadata(&self.directory, true)?;
        let path = self.result_path(locator);
        match fs::symlink_metadata(&path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(format!("native result metadata read failed: {error}")),
            Ok(_) => {}
        }
        private_metadata(&path, false)?;
        let record: Value = serde_json::from_slice(
            &fs::read(&path).map_err(|error| format!("native result read failed: {error}"))?,
        )
        .map_err(|error| format!("native result record is invalid: {error}"))?;
        let content = record["content"]
            .as_str()
            .ok_or_else(|| "native result record lacks content".to_owned())?;
        if record["schema"] != "hsm.native-tool-result.v1"
            || record["locator"] != locator
            || record["content_digest"] != digest(content)
            || record["session_id"].as_str().is_none_or(str::is_empty)
            || record["call_id"].as_str().is_none_or(str::is_empty)
        {
            return Err("native result record identity or digest mismatch".into());
        }
        Ok(Some(record))
    }

    fn put_record(
        &self,
        locator: &str,
        session_id: &str,
        call_id: &str,
        content: &str,
    ) -> Result<(), String> {
        if session_id.trim().is_empty() || call_id.trim().is_empty() || locator.is_empty() {
            return Err("native result identity must not be empty".into());
        }
        let record = json!({
            "schema": "hsm.native-tool-result.v1",
            "locator": locator,
            "session_id": session_id,
            "call_id": call_id,
            "content_digest": digest(content),
            "content": content,
        });
        if let Some(existing) = self.read_record(locator)? {
            return if existing == record {
                Ok(())
            } else {
                Err("native result locator already has different durable evidence".into())
            };
        }
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let temporary = self.directory.join(format!(
            ".pending-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let mut options = OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options
            .open(&temporary)
            .map_err(|error| format!("native result staging failed: {error}"))?;
        let persisted = (|| {
            let bytes = serde_json::to_vec(&record).map_err(|error| error.to_string())?;
            file.write_all(&bytes)
                .and_then(|()| file.sync_all())
                .map_err(|error| format!("native result persistence failed: {error}"))?;
            // A hard link publishes complete bytes without overwriting an
            // existing locator. Readers never see partially written JSON.
            fs::hard_link(&temporary, self.result_path(locator))
                .map_err(|error| format!("native result publication failed: {error}"))?;
            #[cfg(unix)]
            File::open(&self.directory)
                .and_then(|directory| directory.sync_all())
                .map_err(|error| format!("native result directory sync failed: {error}"))?;
            Ok(())
        })();
        drop(file);
        let _ = fs::remove_file(&temporary);
        persisted
    }
}

fn digest(content: &str) -> String {
    format!("sha256:{:x}", Sha256::digest(content.as_bytes()))
}

fn private_metadata(path: &Path, directory: bool) -> Result<(), String> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| format!("native result metadata check failed: {error}"))?;
    if metadata.file_type().is_symlink()
        || (directory && !metadata.is_dir())
        || (!directory && !metadata.is_file())
    {
        return Err("native result storage requires regular private files and directories".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o077 != 0 {
            return Err("native result storage must deny group and other access".into());
        }
    }
    Ok(())
}

#[async_trait::async_trait]
impl SpillStore for FileSpillStore {
    async fn put(
        &self,
        locator: &str,
        session_id: &str,
        call_id: &str,
        content: &str,
    ) -> Result<(), String> {
        let store = self.clone();
        let (locator, session_id, call_id, content) = (
            locator.to_owned(),
            session_id.to_owned(),
            call_id.to_owned(),
            content.to_owned(),
        );
        tokio::task::spawn_blocking(move || {
            store.put_record(&locator, &session_id, &call_id, &content)
        })
        .await
        .map_err(|error| format!("native result persistence worker failed: {error}"))?
    }
}

#[async_trait::async_trait]
impl RecallStore for FileSpillStore {
    async fn get(&self, locator: &str) -> Result<Option<String>, String> {
        let store = self.clone();
        let locator = locator.to_owned();
        tokio::task::spawn_blocking(move || {
            store
                .read_record(&locator)
                .map(|record| record.map(|record| record["content"].as_str().unwrap().to_owned()))
        })
        .await
        .map_err(|error| format!("native result recall worker failed: {error}"))?
    }
}

/// Install the native tool registry without changing its journal authority.
pub(crate) fn install(
    executor: hsm_agent_transport::ProviderTurnExecutor<hsm_agent_provider_http::HttpModel>,
    config: &crate::HeadlessConfig,
    catalog: &crate::mcp_bridge::McpToolCatalog,
    journal: std::sync::Arc<File>,
    pilot_enabled: bool,
) -> anyhow::Result<hsm_agent_transport::ProviderTurnExecutor<hsm_agent_provider_http::HttpModel>> {
    let store = if pilot_enabled {
        let path = config.journal_path.as_deref().ok_or_else(|| {
            anyhow::anyhow!("native compression pilot requires a durable provider journal path")
        })?;
        Some(std::sync::Arc::new(
            FileSpillStore::beside_journal(path).map_err(anyhow::Error::msg)?,
        ))
    } else {
        None
    };
    let recall = store.as_ref().map(|store| {
        std::sync::Arc::new(hsm_agent_transport::ToolOutputRecall::new(store.clone()))
            as std::sync::Arc<dyn hsm_agent_tools::Tool>
    });
    let tools = match recall {
        Some(recall) => catalog.build_tools_with_extra(Some(recall)),
        None => catalog.build_tools(),
    }
    .map_err(|error| anyhow::anyhow!("Company OS MCP tool registry rejected: {error}"))?;
    let journal = std::sync::Arc::new(
        crate::mcp_bridge::McpToolJournal::new(journal, config.host_model_binding.clone())
            .map_err(anyhow::Error::msg)?,
    );
    let mut executor = executor.tools(tools).tool_journal(journal);
    if let Some(store) = store {
        executor = executor
            .spill_store(store, 12 * 1024)
            .observation_projection_policy(
                hsm_agent_transport::ObservationProjectionPolicy::VerifiedEvidenceReceipt {
                    max_quote_lines: 16,
                },
            )
            .evidence_reducer(std::sync::Arc::new(
                hsm_agent_transport::TaskAwareEvidenceReducer,
            ));
    }
    Ok(executor)
}

#[cfg(test)]
mod tests {
    use super::FileSpillStore;
    use hsm_agent_transport::{recall_tool_result, spill_tool_result, RecallStore, SpillStore};
    use std::{path::Path, sync::Arc};

    fn reopen_store(journal: &Path) -> Arc<dyn RecallStore> {
        Arc::new(FileSpillStore::beside_journal(journal).unwrap())
    }

    fn journal_path() -> std::path::PathBuf {
        // The clock alone repeats when two tests start together.
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        std::env::temp_dir().join(format!(
            "hsm-native-recall-{}-{}-{}.jsonl",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ))
    }

    #[tokio::test]
    async fn original_output_survives_native_store_restart() {
        let journal = journal_path();
        let original = "before\nimportant omitted timeout evidence\nafter";
        let store = reopen_store(&journal);
        let spilled = spill_tool_result(store, "native-session", 1, "source-call", original, 10)
            .await
            .unwrap();
        let restarted = reopen_store(&journal);
        let recalled = recall_tool_result(
            restarted,
            "native-session",
            &spilled.locator,
            &spilled.content_digest,
        )
        .await;
        assert_eq!(recalled.expect("original must survive restart"), original);
        std::fs::remove_dir_all(FileSpillStore::artifact_directory(&journal)).unwrap();
    }

    #[tokio::test]
    async fn durable_native_result_rejects_changed_evidence() {
        let journal = journal_path();
        let store = FileSpillStore::beside_journal(&journal).unwrap();
        let locator = "hsm-spill://session/1/call";
        store
            .put(locator, "session", "call", "original")
            .await
            .unwrap();
        store
            .put(locator, "session", "call", "original")
            .await
            .unwrap();
        assert!(store
            .put(locator, "session", "call", "different")
            .await
            .is_err());
        assert_eq!(store.get(locator).await.unwrap().unwrap(), "original");
        std::fs::remove_dir_all(FileSpillStore::artifact_directory(&journal)).unwrap();
    }

    #[tokio::test]
    async fn corrupt_original_is_refused_before_recall() {
        let journal = journal_path();
        let store = FileSpillStore::beside_journal(&journal).unwrap();
        let locator = "hsm-spill://session/1/call";
        store
            .put(locator, "session", "call", "original")
            .await
            .unwrap();
        let path = std::fs::read_dir(FileSpillStore::artifact_directory(&journal))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let mut record: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        record["content"] = serde_json::json!("changed after persistence");
        std::fs::write(path, serde_json::to_vec(&record).unwrap()).unwrap();
        assert!(store
            .get(locator)
            .await
            .unwrap_err()
            .contains("digest mismatch"));
        std::fs::remove_dir_all(FileSpillStore::artifact_directory(&journal)).unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn native_output_artifacts_are_private() {
        use std::os::unix::fs::PermissionsExt;
        let journal = journal_path();
        let store = FileSpillStore::beside_journal(&journal).unwrap();
        store
            .put("hsm-spill://session/1/call", "session", "call", "original")
            .await
            .unwrap();
        let directory = FileSpillStore::artifact_directory(&journal);
        assert_eq!(
            std::fs::metadata(&directory).unwrap().permissions().mode() & 0o777,
            0o700
        );
        let file = std::fs::read_dir(&directory)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        assert_eq!(
            std::fs::metadata(file).unwrap().permissions().mode() & 0o777,
            0o600
        );
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn existing_shared_artifact_directory_is_refused() {
        use std::os::unix::fs::PermissionsExt;
        let journal = journal_path();
        let directory = FileSpillStore::artifact_directory(&journal);
        std::fs::create_dir(&directory).unwrap();
        std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(FileSpillStore::beside_journal(&journal).is_err());
        std::fs::remove_dir(directory).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_artifact_directory_is_refused() {
        let journal = journal_path();
        let directory = FileSpillStore::artifact_directory(&journal);
        let target = journal.with_extension("target");
        std::fs::create_dir(&target).unwrap();
        std::os::unix::fs::symlink(&target, &directory).unwrap();
        assert!(FileSpillStore::beside_journal(&journal).is_err());
        std::fs::remove_file(directory).unwrap();
        std::fs::remove_dir(target).unwrap();
    }
}
