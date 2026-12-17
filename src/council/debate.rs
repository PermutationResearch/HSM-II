//! Debate mode council. Unavailable: use `LLMDebateCouncil` for real deliberation.

use super::{CouncilDecision, CouncilStatus};

/// Placeholder for a mode that can be selected but not run.
pub struct DebateCouncil {
    status: CouncilStatus,
}

impl DebateCouncil {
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
        let reason =
            "Debate mode is unavailable: its argument templates do not provide LLM deliberation";
        self.status = CouncilStatus::Failed {
            error: reason.to_owned(),
        };
        anyhow::bail!(reason)
    }
}

impl Default for DebateCouncil {
    fn default() -> Self {
        Self::new()
    }
}
