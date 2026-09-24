//! Persistent human-approval store for sensitive tool actions.

use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};

use super::control_plane::RuntimeConfig;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalOutcome {
    Allow,
    Deny,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ApprovalRule {
    pub key: String,
    pub outcome: ApprovalOutcome,
    pub scope: String,
    pub actor: String,
    pub updated_unix: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PendingApproval {
    pub id: String,
    pub key: String,
    pub summary: String,
    pub created_unix: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ApprovalStore {
    pub rules: Vec<ApprovalRule>,
    pub pending: Vec<PendingApproval>,
}

#[derive(Clone, Debug)]
pub struct ApprovalService {
    store_path: PathBuf,
    interactive: bool,
}

impl ApprovalService {
    pub fn from_env() -> Self {
        let cfg = RuntimeConfig::from_env();
        Self {
            store_path: cfg.approvals.store_path,
            interactive: cfg.approvals.interactive,
        }
    }

    fn load(&self) -> Result<ApprovalStore> {
        if !self.store_path.exists() {
            return Ok(ApprovalStore::default());
        }
        let raw = fs::read_to_string(&self.store_path)?;
        Ok(serde_json::from_str(&raw)?)
    }

    fn save(&self, store: &ApprovalStore) -> Result<()> {
        let parent = self
            .store_path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        fs::create_dir_all(parent)?;
        let mut staged = tempfile::NamedTempFile::new_in(parent)?;
        staged.write_all(&serde_json::to_vec_pretty(store)?)?;
        staged.as_file().sync_all()?;
        staged
            .persist(&self.store_path)
            .map_err(|error| error.error)?;
        Ok(())
    }

    #[cfg(unix)]
    fn lock_store(&self) -> Result<File> {
        use std::os::fd::AsRawFd;
        use std::os::unix::fs::OpenOptionsExt;

        let mut lock_name = self.store_path.as_os_str().to_os_string();
        lock_name.push(".lock");
        let lock_path = PathBuf::from(lock_name);
        if let Some(parent) = lock_path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            fs::create_dir_all(parent)?;
        }
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(lock_path)?;
        loop {
            // SAFETY: the open file descriptor remains owned by `lock` until it is dropped.
            if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX) } == 0 {
                return Ok(lock);
            }
            let error = std::io::Error::last_os_error();
            if error.kind() != std::io::ErrorKind::Interrupted {
                return Err(error.into());
            }
        }
    }

    #[cfg(not(unix))]
    fn lock_store(&self) -> Result<File> {
        anyhow::bail!("approval store requires an operating-system file lock")
    }

    pub fn evaluate_or_queue(&self, key: &str, summary: &str) -> Result<ApprovalOutcome> {
        let _lock = self.lock_store()?;
        let mut store = self.load()?;
        if let Some(rule) = store.rules.iter().find(|r| r.key == key) {
            return Ok(rule.outcome.clone());
        }
        if self.interactive {
            if !store.pending.iter().any(|p| p.key == key) {
                store.pending.push(PendingApproval {
                    id: format!("appr_{}", uuid::Uuid::new_v4()),
                    key: key.to_string(),
                    summary: summary.to_string(),
                    created_unix: now_unix(),
                });
                self.save(&store)?;
            }
            return Err(anyhow!(
                "approval required for `{}`; use /approve list then /approve allow|deny <key>",
                key
            ));
        }
        Ok(ApprovalOutcome::Deny)
    }

    pub fn list_pending(&self) -> Result<Vec<PendingApproval>> {
        let _lock = self.lock_store()?;
        Ok(self.load()?.pending)
    }

    pub fn decide(&self, key: &str, outcome: ApprovalOutcome, actor: &str) -> Result<()> {
        let _lock = self.lock_store()?;
        let mut store = self.load()?;
        store.pending.retain(|p| p.key != key);
        let mut index: HashMap<String, usize> = HashMap::new();
        for (i, rule) in store.rules.iter().enumerate() {
            index.insert(rule.key.clone(), i);
        }
        let rule = ApprovalRule {
            key: key.to_string(),
            outcome,
            scope: "global".to_string(),
            actor: actor.to_string(),
            updated_unix: now_unix(),
        };
        if let Some(i) = index.get(key).copied() {
            store.rules[i] = rule;
        } else {
            store.rules.push(rule);
        }
        self.save(&store)
    }
}

fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Barrier};

    #[test]
    fn concurrent_decisions_preserve_every_rule() {
        const COUNT: usize = 48;
        let dir = tempfile::tempdir().expect("approval directory");
        let service = ApprovalService {
            store_path: dir.path().join("approvals.json"),
            interactive: true,
        };
        let barrier = Arc::new(Barrier::new(COUNT));
        let handles: Vec<_> = (0..COUNT)
            .map(|index| {
                let service = service.clone();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    barrier.wait();
                    service.decide(&format!("rule-{index}"), ApprovalOutcome::Allow, "test")
                })
            })
            .collect();
        for handle in handles {
            handle.join().expect("decision thread").expect("decision");
        }
        let store = service.load().expect("complete approval store");
        assert_eq!(store.rules.len(), COUNT, "concurrent decisions lost rules");
    }
}
