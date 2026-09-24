//! Machine-written run state for the human-edited personal heartbeat schedule.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

const HEARTBEAT_RUNS_FILE: &str = "personal_heartbeat_runs.json";

#[derive(Default, Serialize, Deserialize)]
pub(super) struct HeartbeatRunState {
    pub(super) last_beat: Option<DateTime<Utc>>,
    #[serde(default)]
    pub(super) actions: HashMap<String, ActionRunRecord>,
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct ActionRunRecord {
    pub(super) attempted_at: DateTime<Utc>,
    pub(super) last_success: Option<DateTime<Utc>>,
    pub(super) success: bool,
    pub(super) tool_call_id: Option<String>,
    #[serde(default)]
    pub(super) summary: String,
}

impl HeartbeatRunState {
    pub(super) fn path(home: &Path) -> PathBuf {
        home.join("memory").join(HEARTBEAT_RUNS_FILE)
    }

    pub(super) fn load(home: &Path) -> Result<Self> {
        let path = Self::path(home);
        match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .with_context(|| format!("parse heartbeat run state {}", path.display())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => {
                Err(error).with_context(|| format!("read heartbeat run state {}", path.display()))
            }
        }
    }

    pub(super) fn save(&self, home: &Path) -> Result<()> {
        let path = Self::path(home);
        let bytes = serde_json::to_vec_pretty(self)?;
        crate::write_atomic(&path, &bytes)
            .with_context(|| format!("write heartbeat run state {}", path.display()))
    }

    pub(super) fn record(
        &mut self,
        key: String,
        success: bool,
        tool_call_id: Option<String>,
        summary: &str,
    ) {
        let now = Utc::now();
        let last_success = if success {
            Some(now)
        } else {
            self.actions
                .get(&key)
                .and_then(|record| record.last_success)
        };
        self.actions.insert(
            key,
            ActionRunRecord {
                attempted_at: now,
                last_success,
                success,
                tool_call_id,
                summary: crate::harness::redact_secrets(summary)
                    .chars()
                    .take(240)
                    .collect(),
            },
        );
    }
}
