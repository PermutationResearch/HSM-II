//! Legacy orchestration data. This mode cannot evaluate or approve proposals.

use super::{CouncilDecision, CouncilId, CouncilMember, CouncilMode, CouncilStatus, Proposal};
use crate::agent::{AgentId, Role};
use serde::{Deserialize, Serialize};

/// Preserves the legacy orchestration API without issuing commands.
pub struct OrchestratorCouncil {
    status: CouncilStatus,
}

impl OrchestratorCouncil {
    pub fn new(_council_id: CouncilId, _members: Vec<CouncilMember>) -> Self {
        Self {
            status: CouncilStatus::NotStarted,
        }
    }

    pub fn status(&self) -> CouncilStatus {
        self.status.clone()
    }

    /// Record the unavailable mode and refuse the proposal.
    pub async fn evaluate(
        &mut self,
        _proposal: &Proposal,
        _mode: CouncilMode,
    ) -> anyhow::Result<CouncilDecision> {
        let reason = "Orchestrator mode is unavailable: it does not evaluate proposals yet";
        self.status = CouncilStatus::Failed {
            error: reason.to_owned(),
        };
        anyhow::bail!(reason);
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SubTask {
    pub id: String,
    pub description: String,
    pub required_role: Role,
    pub assigned_agent: Option<AgentId>,
    pub dependencies: Vec<String>,
    pub estimated_effort: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Command {
    pub commander_id: AgentId,
    pub proposal_id: String,
    pub priority: Priority,
    pub subtask_ids: Vec<String>,
    pub deadline: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub enum Priority {
    Critical,
    High,
    Medium,
    Low,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn orchestration_refuses_to_approve_even_with_an_eligible_commander() {
        let mut council = OrchestratorCouncil::new(
            uuid::Uuid::new_v4(),
            vec![
                CouncilMember {
                    agent_id: 1,
                    role: Role::Architect,
                    expertise_score: f64::NAN,
                    participation_weight: 1.0,
                },
                CouncilMember {
                    agent_id: 2,
                    role: Role::Architect,
                    expertise_score: 0.8,
                    participation_weight: 1.0,
                },
            ],
        );
        let proposal = Proposal::new("refuse", "Review", "No execution authority", 1);
        assert!(matches!(council.status(), CouncilStatus::NotStarted));
        let refusal = council
            .evaluate(&proposal, CouncilMode::Orchestrate)
            .await
            .expect_err("a commander candidate cannot authorize a proposal");
        let reason = "Orchestrator mode is unavailable: it does not evaluate proposals yet";
        assert_eq!(refusal.to_string(), reason);
        assert!(matches!(council.status(), CouncilStatus::Failed { error } if error == reason));
    }
}
