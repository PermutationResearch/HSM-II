//! Dependency-light domain value objects shared by HSM-II crates.
//!
//! Keep this crate boring: no async runtime, no database clients, no HTTP stack.
//! These types are imported by 35+ modules across the codebase.

use serde::{Deserialize, Serialize};
use std::fmt;
use uuid::Uuid;

pub mod dialogue_event;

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

// ── Agent ──────────────────────────────────────────────────────────────

/// Agent in the hypergraph morphogenesis system.
/// Contains identity, drives, and basic behavioral parameters.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Agent {
    pub id: AgentId,
    pub drives: Drives,
    pub learning_rate: f64,
    pub description: String,
    pub role: Role,
    pub bid_bias: f64,
    /// Thermodynamic Wage Metric: JW = E × η × W
    #[serde(default)]
    pub jw: f64,
}

impl Agent {
    pub fn new(id: AgentId, drives: Drives, learning_rate: f64) -> Self {
        Self {
            id,
            drives,
            learning_rate,
            description: String::new(),
            role: Role::Architect,
            bid_bias: 1.0,
            jw: 0.0,
        }
    }

    /// Calculate Thermodynamic Wage Metric: JW = E × η × W
    pub fn calculate_jw(&self, coherence: f64, network_degree: usize) -> f64 {
        let e = self.drives.growth * self.learning_rate;
        let coherence_alignment = 1.0 - (self.drives.harmony - coherence).abs();
        let eta = self.drives.harmony * coherence_alignment.max(0.1);
        let network_amplification = 1.0 + (network_degree as f64 / 10.0).min(2.0);
        let w = self.drives.curiosity * self.drives.transcendence * network_amplification;
        (e * eta * w).clamp(0.0, 1.0)
    }
}

// ── Agent Drives ───────────────────────────────────────────────────────

/// Agent drives that influence bidding and behavior.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Drives {
    pub curiosity: f64,
    pub harmony: f64,
    pub growth: f64,
    pub transcendence: f64,
}

// ── Belief ─────────────────────────────────────────────────────────────

/// Source of a belief in the system.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub enum BeliefSource {
    Observation,
    Reflection,
    Inference,
    UserProvided,
    Prediction,
}

/// A Belief vertex — an opinion the system holds with confidence that evolves.
/// Supports OpenViking-inspired L0/L1/L2 tiered context:
///   L0 (abstract_l0): ~50 token summary for quick relevance filtering
///   L1 (overview_l1): ~500 token overview for navigation/reranking
///   L2 (content):     full belief text for detailed processing
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Belief {
    pub id: usize,
    pub content: String,
    #[serde(default)]
    pub abstract_l0: Option<String>,
    #[serde(default)]
    pub overview_l1: Option<String>,
    pub confidence: f64,
    pub source: BeliefSource,
    pub supporting_evidence: Vec<String>,
    pub contradicting_evidence: Vec<String>,
    pub created_at: u64,
    pub updated_at: u64,
    pub update_count: u32,
    #[serde(default)]
    pub owner_namespace: Option<String>,
    #[serde(default)]
    pub supersedes_belief_id: Option<usize>,
    #[serde(default)]
    pub evidence_belief_ids: Vec<usize>,
    #[serde(default)]
    pub human_committed: bool,
}

// ── Experience ─────────────────────────────────────────────────────────

/// Outcome of an experience in the system.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum ExperienceOutcome {
    Positive { coherence_delta: f64 },
    Negative { coherence_delta: f64 },
    Neutral,
}

/// An Experience — a timestamped record of what happened and the outcome.
/// Supports OpenViking-inspired L0/L1/L2 tiered context.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Experience {
    pub id: usize,
    pub description: String,
    pub context: String,
    #[serde(default)]
    pub abstract_l0: Option<String>,
    #[serde(default)]
    pub overview_l1: Option<String>,
    pub outcome: ExperienceOutcome,
    pub timestamp: u64,
    pub tick: u64,
    pub embedding: Option<Vec<f32>>,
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

    #[test]
    fn belief_source_serializes() {
        let value = serde_json::to_value(BeliefSource::Observation).unwrap();
        assert_eq!(value, "Observation");
    }

    #[test]
    fn experience_outcome_serializes() {
        let pos = ExperienceOutcome::Positive {
            coherence_delta: 0.5,
        };
        let value = serde_json::to_value(&pos).unwrap();
        assert!(value.is_object());
    }
}
