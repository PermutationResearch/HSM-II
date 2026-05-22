//! Governance layer: action tiers, pre-execution ledger, gate enforcement, rollback contracts.
//!
//! # Design
//! Every agent action must be classified into an [`ActionTier`] before it executes.
//! [`GovernanceGate`] checks the tier against a [`TierPolicy`] and returns a [`GateDecision`].
//! [`ActionLedger`] writes an entry to an append-only JSONL file **before** execution so the
//! audit trail is never retroactive. [`RollbackContract`] declares per-action rollback semantics.
//!
//! # Usage
//! ```no_run
//! use hyper_stigmergy::governance::{
//!     ActionLedger, ActionTier, GovernanceGate, LedgerEntry, RollbackContract, TierPolicy,
//! };
//!
//! # async fn example() -> anyhow::Result<()> {
//! let gate = GovernanceGate::new(TierPolicy::default());
//! let decision = gate.evaluate(&ActionTier::HardWrite, &["operator".to_string()]);
//!
//! let ledger = ActionLedger::new("/var/hsmii/governance");
//! let entry = LedgerEntry::new("agent-1", "rebalance_portfolio", ActionTier::HardWrite);
//! ledger.pre_authorize(&entry).await?;
//! // ... execute ...
//! ledger.mark_executed(&entry.entry_id, Ok("success".into())).await?;
//! # Ok(())
//! # }
//! ```

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tokio::io::AsyncWriteExt;
use uuid::Uuid;

// ──────────────────────────────────────────────────────────────────────────────
// Legacy string constants (kept for api/mod.rs backward-compat)
// ──────────────────────────────────────────────────────────────────────────────

/// Short RACI summary for belief sources, supervision, federation, tools, and model changes.
pub const RACI_SUMMARY: &str = r#"HSM-II governance defaults (adapt per org):
- Belief sources: Researcher/owner (A) approves automated sources above org thresholds; Operator (R) runs ingestion; Audit (C) reviews quarterly.
- Supervision-loop weights / exploration: ML/Platform (A); Runtime (R); Security (C) on autonomy increases.
- Federation trust edges: Security (A) for peer onboarding; SRE (R) for partition behavior; Legal (C) for data scope.
- Tool deployment & allowlists: Security (A); Dev (R); SRE (C) for prod.
- Model upgrades: Model owner (A); Infra (R); Compliance (C).
"#;

/// Incident response outline when coherence optima diverge from task success or state forks.
pub const INCIDENT_PLAYBOOK: &str = r#"1. Freeze mutations: set HSM_FREEZE_MUTATIONS=1 (operator) or stop supervision ticks.
2. Snapshot world + decision_log for audit; note tick_count and schema format_version.
3. Resolve narrative conflicts via explicit supersedes_belief_id / owner_namespace rules — avoid silent merges.
4. Roll back to last known-good embedded snapshot if integrity checks fail.
5. Post-mortem: compare held-out task metrics vs internal coherence; adjust GuardrailWeights and exploration epsilon.
"#;

/// Federation operator expectations (conflict + partition).
pub const FEDERATION_OPERATIONS: &str = r#"Trust edges are scoped grants — not blanket write access. Under partition, prefer read-only degrade until quorum-based merge; document merge strategy per artifact type (beliefs vs edges)."#;

// ──────────────────────────────────────────────────────────────────────────────
// ActionTier — classification for every agent action
// ──────────────────────────────────────────────────────────────────────────────

/// Tiered classification of agent actions by reversibility and impact.
///
/// Tiers form a total order: `ReadOnly < SoftWrite < HardWrite < Irreversible`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionTier {
    /// Queries, reads, computations — no state change.
    ReadOnly,
    /// Draft outputs, staging, reversible writes (e.g. pending recommendations).
    SoftWrite,
    /// Committed writes that can be undone within the rollback window (e.g. rebalance order).
    HardWrite,
    /// Regulatory filings, external broadcasts — cannot be recalled after execution.
    Irreversible,
}

impl std::fmt::Display for ActionTier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ReadOnly => write!(f, "read_only"),
            Self::SoftWrite => write!(f, "soft_write"),
            Self::HardWrite => write!(f, "hard_write"),
            Self::Irreversible => write!(f, "irreversible"),
        }
    }
}

// ──────────────────────────────────────────────────────────────────────────────
// TierPolicy + GovernanceGate
// ──────────────────────────────────────────────────────────────────────────────

/// Configures which tiers auto-approve and which require human roles.
#[derive(Clone, Debug)]
pub struct TierPolicy {
    /// All tiers at or below this level are auto-approved without human sign-off.
    pub max_auto_approve: ActionTier,
    /// Roles required to execute a `HardWrite` action. All must be present.
    pub hard_write_requires: Vec<String>,
    /// Roles required to execute an `Irreversible` action (dual-approval pattern).
    pub irreversible_requires: Vec<String>,
}

impl Default for TierPolicy {
    fn default() -> Self {
        Self {
            max_auto_approve: ActionTier::SoftWrite,
            hard_write_requires: vec!["operator".to_string()],
            irreversible_requires: vec!["operator".to_string(), "compliance".to_string()],
        }
    }
}

/// Result of the governance gate evaluation for a proposed action.
#[derive(Debug, Serialize)]
#[serde(tag = "decision", rename_all = "snake_case")]
pub enum GateDecision {
    /// Action can proceed without human intervention.
    AutoApproved,
    /// Action requires sign-off from the listed roles before execution.
    RequiresApproval { roles: Vec<String> },
    /// Action is denied outright (e.g. tier Irreversible but no compliance role present).
    Denied { reason: String },
}

/// Enforces tier-based authorization. Sits outside agent control — agents cannot bypass this.
pub struct GovernanceGate {
    policy: TierPolicy,
}

impl GovernanceGate {
    pub fn new(policy: TierPolicy) -> Self {
        Self { policy }
    }

    /// Evaluate whether `actor_roles` are sufficient to execute an action of the given tier.
    pub fn evaluate(&self, tier: &ActionTier, actor_roles: &[String]) -> GateDecision {
        if tier <= &self.policy.max_auto_approve {
            return GateDecision::AutoApproved;
        }

        let required = match tier {
            ActionTier::HardWrite => &self.policy.hard_write_requires,
            ActionTier::Irreversible => &self.policy.irreversible_requires,
            // ReadOnly / SoftWrite already handled above
            _ => return GateDecision::AutoApproved,
        };

        let missing: Vec<String> = required
            .iter()
            .filter(|r| !actor_roles.contains(r))
            .cloned()
            .collect();

        if missing.is_empty() {
            GateDecision::AutoApproved
        } else if tier == &ActionTier::Irreversible {
            // Irreversible actions require ALL required roles — deny if any missing
            GateDecision::Denied {
                reason: format!(
                    "irreversible action requires all of {:?}; missing: {:?}",
                    required, missing
                ),
            }
        } else {
            GateDecision::RequiresApproval { roles: missing }
        }
    }

    /// Convenience: returns `true` if the action is auto-approved.
    pub fn is_auto_approved(&self, tier: &ActionTier, actor_roles: &[String]) -> bool {
        matches!(self.evaluate(tier, actor_roles), GateDecision::AutoApproved)
    }

    /// Evaluate a proposed action against a verified delegation credential chain.
    ///
    /// The chain must already be decoded (via [`crate::delegation::DelegationCredential::verify_chain`]).
    /// The leaf credential's scope ceiling is checked against `tier` before falling
    /// through to the standard role-based policy.
    ///
    /// # Returns
    /// - [`GateDecision::Denied`] if the chain is empty, the leaf is expired, or
    ///   the leaf scope ceiling is below `tier`.
    /// - Otherwise delegates to [`Self::evaluate`] with the actor roles from the policy.
    pub fn evaluate_with_credential(
        &self,
        tier: &ActionTier,
        chain: &[crate::delegation::DelegationCredential],
    ) -> GateDecision {
        if chain.is_empty() {
            return GateDecision::Denied {
                reason: "empty credential chain".into(),
            };
        }

        let leaf = chain.last().unwrap();

        if leaf.is_expired() {
            return GateDecision::Denied {
                reason: "leaf credential expired".into(),
            };
        }

        if &leaf.scope.max_tier < tier {
            return GateDecision::Denied {
                reason: format!(
                    "credential scope ceiling ({}) is below required tier ({})",
                    leaf.scope.max_tier, tier
                ),
            };
        }

        // Credential is valid and covers the tier — check spend limit if relevant.
        // For the gate decision itself, fall through to the standard tier policy.
        // The caller is responsible for enforcing spend limits from leaf.scope.spend_limit_usd.
        self.evaluate(tier, &[])
    }
}

// ──────────────────────────────────────────────────────────────────────────────
// ActionLedger — append-only pre-execution audit log
// ──────────────────────────────────────────────────────────────────────────────

/// One row in the action ledger.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LedgerEntry {
    pub entry_id: String,
    pub agent_id: String,
    pub action_type: String,
    pub tier: ActionTier,
    /// Sanitised summary of inputs — must NOT contain credentials or PII.
    pub inputs_summary: serde_json::Value,
    pub timestamp_unix: u64,
    pub pre_authorized_by: Option<String>,
    /// The leaf [`crate::delegation::DelegationCredential`] id that authorized this action.
    /// `None` for actions authorized by role policy rather than a credential chain.
    pub credential_id: Option<String>,
    /// Full ordered chain of credential ids from root (human grant) to leaf.
    /// Allows any verifier to reconstruct the authorization path from the ledger.
    #[serde(default)]
    pub credential_chain_ids: Vec<String>,
    /// `false` until [`ActionLedger::mark_executed`] is called.
    pub executed: bool,
    pub outcome: Option<LedgerOutcome>,
    /// Seconds after execution during which rollback is valid (0 = no window).
    pub rollback_window_secs: u64,
}

impl LedgerEntry {
    pub fn new(
        agent_id: impl Into<String>,
        action_type: impl Into<String>,
        tier: ActionTier,
    ) -> Self {
        Self {
            entry_id: Uuid::new_v4().to_string(),
            agent_id: agent_id.into(),
            action_type: action_type.into(),
            tier,
            inputs_summary: serde_json::Value::Null,
            timestamp_unix: now_unix(),
            pre_authorized_by: None,
            credential_id: None,
            credential_chain_ids: vec![],
            executed: false,
            outcome: None,
            rollback_window_secs: 300, // 5 min default
        }
    }

    pub fn with_inputs(mut self, inputs: serde_json::Value) -> Self {
        self.inputs_summary = inputs;
        self
    }

    pub fn with_authorized_by(mut self, role: impl Into<String>) -> Self {
        self.pre_authorized_by = Some(role.into());
        self
    }

    /// Attach a verified delegation credential chain to this entry.
    ///
    /// `chain` is the ordered list from root to leaf, as returned by
    /// [`crate::delegation::DelegationCredential::verify_chain`].
    /// The leaf credential id is stored in `credential_id`; all ids in `credential_chain_ids`.
    pub fn with_credential_chain(
        mut self,
        chain: &[crate::delegation::DelegationCredential],
    ) -> Self {
        if let Some(leaf) = chain.last() {
            self.credential_id = Some(leaf.id.clone());
            self.pre_authorized_by = Some(leaf.issuer.as_key());
        }
        self.credential_chain_ids = chain.iter().map(|c| c.id.clone()).collect();
        self
    }

    pub fn with_rollback_window(mut self, secs: u64) -> Self {
        self.rollback_window_secs = secs;
        self
    }
}

/// Terminal outcome of a ledger entry.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "status")]
pub enum LedgerOutcome {
    Success { detail: String },
    Failure { detail: String },
    RolledBack { reason: String },
}

/// Append-only JSONL audit ledger. Writes happen **before** execution.
///
/// Each append is a single line of JSON followed by `\n`. The file is never
/// truncated or rewritten — only new lines are added.
pub struct ActionLedger {
    path: PathBuf,
}

impl ActionLedger {
    pub fn new(dir: impl AsRef<Path>) -> Self {
        Self {
            path: dir.as_ref().join("action_ledger.jsonl"),
        }
    }

    /// Write an entry BEFORE execution begins. Call this first, always.
    pub async fn pre_authorize(&self, entry: &LedgerEntry) -> std::io::Result<()> {
        let v = serde_json::to_value(entry)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()))?;
        self.append_raw(&v).await
    }

    /// Record successful or failed execution against a prior `pre_authorize` entry.
    pub async fn mark_executed(
        &self,
        entry_id: &str,
        outcome: Result<String, String>,
    ) -> std::io::Result<()> {
        let row = match outcome {
            Ok(detail) => serde_json::json!({
                "entry_id": entry_id,
                "event": "executed",
                "outcome": {"status": "success", "detail": detail},
                "timestamp_unix": now_unix()
            }),
            Err(detail) => serde_json::json!({
                "entry_id": entry_id,
                "event": "executed",
                "outcome": {"status": "failure", "detail": detail},
                "timestamp_unix": now_unix()
            }),
        };
        self.append_raw(&row).await
    }

    /// Record a rollback for a prior entry.
    pub async fn mark_rolled_back(&self, entry_id: &str, reason: &str) -> std::io::Result<()> {
        let row = serde_json::json!({
            "entry_id": entry_id,
            "event": "rolled_back",
            "outcome": {"status": "rolled_back", "reason": reason},
            "timestamp_unix": now_unix()
        });
        self.append_raw(&row).await
    }

    async fn append_raw(&self, v: &serde_json::Value) -> std::io::Result<()> {
        if let Some(parent) = self.path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let mut f = tokio::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .await?;
        let line = serde_json::to_string(v)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()))?;
        f.write_all(line.as_bytes()).await?;
        f.write_all(b"\n").await?;
        Ok(())
    }
}

// ──────────────────────────────────────────────────────────────────────────────
// RollbackContract
// ──────────────────────────────────────────────────────────────────────────────

/// Declares the rollback semantics for a specific executed action.
///
/// Must be defined at design time — not after-the-fact. Every `HardWrite` action
/// must produce a `RollbackContract` before it executes.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RollbackContract {
    pub entry_id: String,
    pub can_rollback: bool,
    /// How many seconds after execution the rollback window is open.
    pub rollback_window_secs: u64,
    /// Human-readable procedure to execute the rollback.
    pub rollback_procedure: Option<String>,
    /// Identifiers (agent IDs, email addresses, etc.) to notify if rollback is triggered.
    pub notify_on_rollback: Vec<String>,
    /// Populated only when `can_rollback = false` — must explain why.
    pub reason_if_irreversible: Option<String>,
    pub created_unix: u64,
}

impl RollbackContract {
    /// Create a contract for a reversible action.
    pub fn reversible(
        entry_id: impl Into<String>,
        window_secs: u64,
        procedure: impl Into<String>,
    ) -> Self {
        Self {
            entry_id: entry_id.into(),
            can_rollback: true,
            rollback_window_secs: window_secs,
            rollback_procedure: Some(procedure.into()),
            notify_on_rollback: vec![],
            reason_if_irreversible: None,
            created_unix: now_unix(),
        }
    }

    /// Create a contract for a fully irreversible action — must justify it.
    pub fn irreversible(entry_id: impl Into<String>, reason: impl Into<String>) -> Self {
        Self {
            entry_id: entry_id.into(),
            can_rollback: false,
            rollback_window_secs: 0,
            rollback_procedure: None,
            notify_on_rollback: vec![],
            reason_if_irreversible: Some(reason.into()),
            created_unix: now_unix(),
        }
    }

    pub fn with_notify(mut self, notifiees: Vec<String>) -> Self {
        self.notify_on_rollback = notifiees;
        self
    }

    /// Returns `true` if `elapsed_secs` is still within the rollback window.
    pub fn is_within_window(&self, elapsed_secs: u64) -> bool {
        self.can_rollback && elapsed_secs < self.rollback_window_secs
    }

    /// Elapsed seconds since this contract was created.
    pub fn elapsed_secs(&self) -> u64 {
        now_unix().saturating_sub(self.created_unix)
    }
}

// ──────────────────────────────────────────────────────────────────────────────
// Helpers
// ──────────────────────────────────────────────────────────────────────────────

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

// ──────────────────────────────────────────────────────────────────────────────
// Tests
// ──────────────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tier_ordering() {
        assert!(ActionTier::ReadOnly < ActionTier::SoftWrite);
        assert!(ActionTier::SoftWrite < ActionTier::HardWrite);
        assert!(ActionTier::HardWrite < ActionTier::Irreversible);
    }

    #[test]
    fn gate_auto_approves_soft_write_by_default() {
        let gate = GovernanceGate::new(TierPolicy::default());
        assert!(gate.is_auto_approved(&ActionTier::ReadOnly, &[]));
        assert!(gate.is_auto_approved(&ActionTier::SoftWrite, &[]));
    }

    #[test]
    fn gate_requires_approval_for_hard_write() {
        let gate = GovernanceGate::new(TierPolicy::default());
        let decision = gate.evaluate(&ActionTier::HardWrite, &[]);
        assert!(matches!(decision, GateDecision::RequiresApproval { .. }));
    }

    #[test]
    fn gate_approves_hard_write_with_operator_role() {
        let gate = GovernanceGate::new(TierPolicy::default());
        assert!(gate.is_auto_approved(&ActionTier::HardWrite, &["operator".to_string()]));
    }

    #[test]
    fn gate_denies_irreversible_with_missing_compliance() {
        let gate = GovernanceGate::new(TierPolicy::default());
        let decision = gate.evaluate(&ActionTier::Irreversible, &["operator".to_string()]);
        assert!(matches!(decision, GateDecision::Denied { .. }));
    }

    #[test]
    fn gate_approves_irreversible_with_both_roles() {
        let gate = GovernanceGate::new(TierPolicy::default());
        assert!(gate.is_auto_approved(
            &ActionTier::Irreversible,
            &["operator".to_string(), "compliance".to_string()]
        ));
    }

    #[test]
    fn rollback_contract_window_check() {
        let c = RollbackContract::reversible("e1", 300, "cancel order via API");
        assert!(c.is_within_window(0));
        assert!(c.is_within_window(299));
        assert!(!c.is_within_window(300));
        assert!(!c.is_within_window(9999));
    }

    #[test]
    fn irreversible_contract_never_rollbackable() {
        let c = RollbackContract::irreversible("e2", "regulatory filing cannot be recalled");
        assert!(!c.is_within_window(0));
        assert!(c.reason_if_irreversible.is_some());
    }

    #[tokio::test]
    async fn ledger_writes_without_error() {
        let dir = tempfile::tempdir().unwrap();
        let ledger = ActionLedger::new(dir.path());
        let entry = LedgerEntry::new("agent-1", "send_report", ActionTier::Irreversible)
            .with_authorized_by("compliance")
            .with_rollback_window(0);
        ledger.pre_authorize(&entry).await.unwrap();
        ledger
            .mark_executed(&entry.entry_id, Ok("report sent".into()))
            .await
            .unwrap();
        let path = dir.path().join("action_ledger.jsonl");
        let content = std::fs::read_to_string(path).unwrap();
        let lines: Vec<&str> = content.lines().collect();
        assert_eq!(lines.len(), 2);
        let first: serde_json::Value = serde_json::from_str(lines[0]).unwrap();
        assert_eq!(first["agent_id"], "agent-1");
        assert_eq!(first["executed"], false);
    }
}
