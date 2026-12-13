//! Legacy debate data and trace summaries. Evaluation requires a deliberating council.

use super::{
    CouncilDecision, CouncilEvidence, CouncilId, CouncilMember, CouncilMode, CouncilStatus,
    Proposal, TraceSummarizer,
};
use crate::agent::AgentId;
use crate::social_memory::SocialMemory;
use crate::stigmergic_policy::StigmergicMemory;
use serde::{Deserialize, Serialize};

/// Preserves the legacy debate API without generating template decisions.
pub struct DebateCouncil {
    status: CouncilStatus,
}

impl DebateCouncil {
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
        let reason =
            "Debate mode is unavailable: its argument templates do not provide LLM deliberation";
        self.status = CouncilStatus::Failed {
            error: reason.to_owned(),
        };
        anyhow::bail!(reason);
    }

    /// Enrich proposal with trace summary for better deliberation
    pub fn enrich_with_trace_summary(
        &self,
        proposal: &mut Proposal,
        stigmergic_memory: &StigmergicMemory,
        social_memory: Option<&SocialMemory>,
        current_tick: u64,
    ) {
        let summarizer = TraceSummarizer::default();
        let summary = summarizer.summarize_for_council(
            stigmergic_memory,
            social_memory,
            current_tick,
            proposal.task_key.as_deref(),
        );

        // Create or update proposal context with summarized bullets
        let bullets = summarizer
            .to_bullet_points(&summary)
            .lines()
            .map(|s| s.to_string())
            .collect();

        if let Some(ref mut context) = proposal.stigmergic_context {
            context.graph_snapshot_bullets = bullets;
        } else {
            proposal.stigmergic_context = Some(super::StigmergicCouncilContext {
                preferred_agent: None,
                preferred_tool: None,
                confidence: 0.5,
                require_council_review: false,
                rationale: "Auto-populated from trace summary".to_string(),
                evidence: vec![],
                graph_snapshot_bullets: bullets,
                graph_queries: vec![],
            });
        }
    }

    /// Get formatted trace summary for prompt injection
    pub fn format_trace_summary_for_prompt(
        &self,
        stigmergic_memory: &StigmergicMemory,
        social_memory: Option<&SocialMemory>,
        current_tick: u64,
        task_key: Option<&str>,
    ) -> String {
        let summarizer = TraceSummarizer::default();
        let summary = summarizer.summarize_for_council(
            stigmergic_memory,
            social_memory,
            current_tick,
            task_key,
        );
        summarizer.to_bullet_points(&summary)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DebateRound {
    pub number: usize,
    pub phase: DebatePhase,
    pub arguments: Vec<Argument>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Argument {
    pub agent_id: AgentId,
    pub stance: Stance,
    pub content: String,
    #[serde(default)]
    pub evidence: Vec<CouncilEvidence>,
    pub round: usize,
    pub responding_to: Option<AgentId>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub enum DebatePhase {
    Opening,
    Rebuttal,
    Synthesis,
    FinalVote,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub enum Stance {
    For,
    Against,
    Neutral,
    Cautious,
    Curious,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn debate_without_members_refuses_to_issue_a_decision() {
        let mut council = DebateCouncil::new(uuid::Uuid::new_v4(), Vec::new());
        let proposal = Proposal::new("refuse", "Review", "No voting authority", 1);
        assert!(matches!(council.status(), CouncilStatus::NotStarted));
        let refusal = council
            .evaluate(&proposal, CouncilMode::Debate)
            .await
            .expect_err("template debate must not issue a decision");
        let reason =
            "Debate mode is unavailable: its argument templates do not provide LLM deliberation";
        assert_eq!(refusal.to_string(), reason);
        assert!(matches!(council.status(), CouncilStatus::Failed { error } if error == reason));
    }
}
