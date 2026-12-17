//! Orchestrate mode council. Unavailable: it has no way to evaluate a proposal yet.

use super::{CouncilDecision, CouncilStatus};

/// Placeholder for a mode that can be selected but not run.
pub struct OrchestratorCouncil {
    status: CouncilStatus,
}

impl OrchestratorCouncil {
    pub fn new() -> Self {
        Self {
            status: CouncilStatus::NotStarted,
        }
    }

    pub fn status(&self) -> CouncilStatus {
        self.status.clone()
    }

    /// Always fails, so a caller never mistakes a canned answer for a decision.
    pub async fn evaluate(&mut self) -> anyhow::Result<CouncilDecision> {
        let reason = "Orchestrator mode is unavailable: it does not evaluate proposals yet";
        self.status = CouncilStatus::Failed {
            error: reason.to_owned(),
        };
        anyhow::bail!(reason)
    }
}

impl Default for OrchestratorCouncil {
    fn default() -> Self {
        Self::new()
    }
}
