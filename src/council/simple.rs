//! Simple mode council - direct voting with minimal overhead.
//!
//! Simple mode is designed for routine decisions requiring quick consensus.
//! Agents vote based on role-weighted preferences without full deliberation.

use super::{
    CouncilDecision, CouncilId, CouncilMember, CouncilMode, CouncilStatus, Decision, ExecutionPlan,
    ExecutionStep, Proposal,
};
use crate::agent::{AgentId, Role};
use serde::{Deserialize, Serialize};

fn finite_unit_or(value: f64, fallback: f64) -> f64 {
    if value.is_finite() {
        value.clamp(0.0, 1.0)
    } else {
        fallback.clamp(0.0, 1.0)
    }
}

fn finite_weight_or(value: f64, fallback: f64) -> f64 {
    if value.is_finite() {
        value.max(0.0)
    } else {
        fallback.max(0.0)
    }
}

/// A council operating in simple mode
pub struct SimpleCouncil {
    council_id: CouncilId,
    members: Vec<CouncilMember>,
    votes: Vec<Vote>,
    status: CouncilStatus,
}

impl SimpleCouncil {
    pub fn new(council_id: CouncilId, members: Vec<CouncilMember>) -> Self {
        Self {
            council_id,
            members,
            votes: Vec::new(),
            status: CouncilStatus::NotStarted,
        }
    }

    pub fn status(&self) -> CouncilStatus {
        self.status.clone()
    }

    /// Evaluate a proposal through simple voting
    pub async fn evaluate(
        &mut self,
        proposal: &Proposal,
        mode: CouncilMode,
    ) -> anyhow::Result<CouncilDecision> {
        self.status = CouncilStatus::InProgress {
            step: "voting".to_string(),
            progress_pct: 0.5,
        };

        // Collect votes from all members
        let mut votes = Vec::new();
        for member in self.members.iter() {
            let vote = self.cast_vote(member, proposal);
            votes.push(vote);
        }

        self.votes = votes;

        // Calculate weighted result
        let (decision, confidence) = self.tally_votes();

        self.status = CouncilStatus::Completed {
            decision: Box::new(decision.clone()),
        };

        let execution_plan = if matches!(decision, Decision::Approve) {
            Some(self.create_simple_plan(proposal))
        } else {
            None
        };

        Ok(CouncilDecision {
            council_id: self.council_id,
            proposal_id: proposal.id.clone(),
            decision,
            confidence,
            participating_agents: self.members.iter().map(|m| m.agent_id).collect(),
            execution_plan,
            decided_at: current_timestamp(),
            mode_used: mode,
            metadata: proposal
                .stigmergic_context
                .as_ref()
                .map(|ctx| ctx.audit_metadata())
                .unwrap_or_default(),
        })
    }

    fn cast_vote(&self, member: &CouncilMember, proposal: &Proposal) -> Vote {
        // Role-based voting heuristics
        let mut approval_probability = match member.role {
            Role::Architect => {
                if proposal.description.contains("structure")
                    || proposal.description.contains("improve")
                {
                    0.8
                } else {
                    0.6
                }
            }
            Role::Catalyst => {
                if proposal.description.contains("innovation")
                    || proposal.description.contains("experiment")
                {
                    0.9
                } else {
                    0.7
                }
            }
            Role::Critic => {
                if proposal.complexity > 0.7 {
                    0.4 // Skeptical of complex proposals
                } else {
                    0.6
                }
            }
            Role::Explorer => {
                if proposal.description.contains("explore") || proposal.description.contains("new")
                {
                    0.85
                } else {
                    0.65
                }
            }
            Role::Chronicler => {
                if proposal.description.contains("document")
                    || proposal.description.contains("record")
                {
                    0.9
                } else {
                    0.7
                }
            }
            Role::Coder => {
                if proposal.description.contains("code")
                    || proposal.description.contains("implement")
                    || proposal.description.contains("tool")
                    || proposal.description.contains("debug")
                {
                    0.85
                } else {
                    0.6
                }
            }
        };

        if let Some(context) = &proposal.stigmergic_context {
            let context_confidence = finite_unit_or(context.confidence, 0.0);
            if context.require_council_review {
                approval_probability *= 0.9;
            }
            if Some(member.agent_id) == context.preferred_agent {
                approval_probability = (approval_probability + 0.15 * context_confidence).min(0.98);
            } else if context.preferred_agent.is_some() && context_confidence > 0.65 {
                approval_probability = (approval_probability - 0.05 * context_confidence).max(0.05);
            }
        }

        // Add some randomness based on expertise (experts more certain)
        let certainty = finite_unit_or(member.expertise_score, 0.5);
        let final_prob =
            finite_unit_or(approval_probability, 0.5) * certainty + 0.5 * (1.0 - certainty);

        let value = if final_prob > 0.5 {
            VoteValue::Approve
        } else {
            VoteValue::Reject
        };

        Vote {
            agent_id: member.agent_id,
            value,
            weight: finite_weight_or(member.participation_weight, 1.0),
            reasoning: format!("{:?} vote based on role expertise", member.role),
        }
    }

    fn tally_votes(&self) -> (Decision, f64) {
        let mut approve_weight = 0.0;
        let mut _reject_weight = 0.0;
        let mut total_weight = 0.0;

        for vote in &self.votes {
            let weight = finite_weight_or(vote.weight, 0.0);
            total_weight += weight;
            match vote.value {
                VoteValue::Approve => approve_weight += weight,
                VoteValue::Reject => _reject_weight += weight,
                VoteValue::Abstain => {}
            }
        }

        if total_weight == 0.0 {
            return (
                Decision::Defer {
                    reason: "No votes cast".to_string(),
                },
                0.0,
            );
        }

        let approval_ratio = approve_weight / total_weight;

        if approval_ratio > 0.66 {
            (Decision::Approve, approval_ratio)
        } else if approval_ratio < 0.33 {
            (Decision::Reject, 1.0 - approval_ratio)
        } else {
            (
                Decision::Defer {
                    reason: "No clear majority".to_string(),
                },
                0.5,
            )
        }
    }

    fn create_simple_plan(&self, proposal: &Proposal) -> ExecutionPlan {
        ExecutionPlan {
            steps: vec![
                ExecutionStep {
                    sequence: 1,
                    description: format!("Execute: {}", proposal.title),
                    assigned_agent: proposal
                        .stigmergic_context
                        .as_ref()
                        .and_then(|ctx| ctx.preferred_agent)
                        .or(Some(proposal.proposer)),
                    dependencies: vec![],
                },
                ExecutionStep {
                    sequence: 2,
                    description: "Verify completion".to_string(),
                    assigned_agent: Some(proposal.proposer),
                    dependencies: vec![1],
                },
            ],
            estimated_duration_ms: 30000,
            rollback_strategy: Some("Manual revert".to_string()),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Vote {
    pub agent_id: AgentId,
    pub value: VoteValue,
    pub weight: f64,
    pub reasoning: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub enum VoteValue {
    Approve,
    Reject,
    Abstain,
}

fn current_timestamp() -> u64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::council::{CouncilMode, StigmergicCouncilContext};

    #[tokio::test]
    async fn simple_council_ignores_non_finite_vote_inputs() {
        let members = vec![
            CouncilMember {
                agent_id: 1,
                role: Role::Architect,
                expertise_score: f64::NAN,
                participation_weight: f64::INFINITY,
            },
            CouncilMember {
                agent_id: 2,
                role: Role::Critic,
                expertise_score: f64::INFINITY,
                participation_weight: f64::NAN,
            },
        ];
        let mut proposal = Proposal::new("p1", "Implement tool", "implement code tool", 1);
        proposal.stigmergic_context = Some(StigmergicCouncilContext {
            preferred_agent: Some(1),
            preferred_tool: None,
            confidence: f64::NAN,
            require_council_review: true,
            rationale: "test".to_string(),
            evidence: vec![],
            graph_snapshot_bullets: vec![],
            graph_queries: vec![],
        });
        let mut council = SimpleCouncil::new(uuid::Uuid::new_v4(), members);

        let decision = council
            .evaluate(&proposal, CouncilMode::Simple)
            .await
            .expect("simple council should evaluate");

        assert!(decision.confidence.is_finite());
        assert!(council.votes.iter().all(|vote| vote.weight.is_finite()));
    }
}
