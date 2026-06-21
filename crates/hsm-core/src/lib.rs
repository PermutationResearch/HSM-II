//! Dependency-light domain value objects shared by HSM-II crates.
//!
//! Keep this crate boring: no async runtime, no database clients, no HTTP stack.
//! These types are imported by 35+ modules across the codebase.

use serde::{Deserialize, Serialize};
use std::fmt;
use uuid::Uuid;

// ── Agent Identity ──────────────────────────────────────────────────────

/// Unique agent identifier. u64 for simplicity and performance.
pub type AgentId = u64;

/// Agent roles in the hypergraph morphogenesis system.
/// Each role has a different bidding bias and behavioral tendency.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum Role {
    #[default]
    Architect,
    Catalyst,
    Chronicler,
    /// Evidence rigor, risk assessment — skeptical evaluator
    Critic,
    /// Diversity probe, novelty seeking — encourages exploration
    Explorer,
    /// Code specialist — uses read/bash/edit/write/grep/find/ls tools
    Coder,
}

impl Role {
    /// Total number of distinct roles (for diversity calculations)
    pub const COUNT: usize = 6;

    /// Human-readable name for each role
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Architect => "Architect",
            Self::Catalyst => "Catalyst",
            Self::Chronicler => "Chronicler",
            Self::Critic => "Critic",
            Self::Explorer => "Explorer",
            Self::Coder => "Coder",
        }
    }
}

impl fmt::Display for Role {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
pub struct CompanyId(pub Uuid);

impl CompanyId {
    pub fn new(id: Uuid) -> Self {
        Self(id)
    }

    pub fn into_uuid(self) -> Uuid {
        self.0
    }
}

impl fmt::Display for CompanyId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskState {
    Open,
    InProgress,
    Blocked,
    WaitingAdmin,
    Done,
    Closed,
    Cancelled,
}

impl TaskState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::InProgress => "in_progress",
            Self::Blocked => "blocked",
            Self::WaitingAdmin => "waiting_admin",
            Self::Done => "done",
            Self::Closed => "closed",
            Self::Cancelled => "cancelled",
        }
    }
}

impl fmt::Display for TaskState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_state_serializes_as_company_os_state_value() {
        let value = serde_json::to_value(TaskState::InProgress).unwrap();
        assert_eq!(value, "in_progress");
    }

    #[test]
    fn role_serializes_as_string() {
        let value = serde_json::to_value(Role::Coder).unwrap();
        assert_eq!(value, "Coder");
    }

    #[test]
    fn role_display_matches_as_str() {
        assert_eq!(Role::Architect.to_string(), "Architect");
        assert_eq!(Role::Catalyst.to_string(), "Catalyst");
        assert_eq!(Role::Chronicler.to_string(), "Chronicler");
        assert_eq!(Role::Critic.to_string(), "Critic");
        assert_eq!(Role::Explorer.to_string(), "Explorer");
        assert_eq!(Role::Coder.to_string(), "Coder");
    }

    #[test]
    fn role_count_is_six() {
        assert_eq!(Role::COUNT, 6);
    }

    #[test]
    fn agent_id_is_u64() {
        let id: AgentId = 42;
        assert_eq!(id, 42u64);
    }
}
