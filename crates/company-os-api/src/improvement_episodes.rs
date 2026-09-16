//! Surface-neutral request and projection contracts for Improvement Episodes.

use company_os_core::improvement_episode::{
    ImprovementBudget, ImprovementEpisode, ProtectedEvaluator,
};
use company_os_core::improvement_episode_store::StoredImprovementEpisode;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const IMPROVEMENT_STORY_SCHEMA: &str = "hsm.company_os.improvement_story.v1";

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateImprovementEpisodeRequest {
    pub improvement_key: String,
    pub episode_id: Uuid,
    pub source_decision_episode_id: Uuid,
    pub source_outcome_observation_id: Uuid,
    pub learning_proposal_id: Uuid,
    pub evaluator: ProtectedEvaluator,
    pub budget: ImprovementBudget,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BindImprovementEvaluationRequest {
    pub source_eval_run_id: Uuid,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BindImprovementPromotionRequest {
    pub source_promotion_id: Uuid,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BindImprovementSuccessorRequest {
    pub source_cycle_id: Uuid,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImprovementEvaluationState {
    NotLinked,
    FailedOrInconclusive,
    Passed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImprovementPromotionState {
    NotLinked,
    Promoted,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImprovementSuccessorState {
    NotLinked,
    Observed,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ImprovementStoryV1 {
    pub schema: String,
    pub episode: StoredImprovementEpisode,
    pub evaluation_state: ImprovementEvaluationState,
    pub promotion_state: ImprovementPromotionState,
    pub successor_state: ImprovementSuccessorState,
    /// True only when the existing observed-cycle finalizer supplied canonical
    /// evidence that the promoted state reached and affected a successor run.
    pub learning_loop_closed: bool,
    /// Always false. This projection can report promotion but cannot authorize it.
    pub has_promotion_authority: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ImprovementStoryError {
    pub code: &'static str,
    pub field: &'static str,
}

impl ImprovementStoryV1 {
    pub fn try_from_stored(
        episode: StoredImprovementEpisode,
    ) -> Result<Self, ImprovementStoryError> {
        ImprovementEpisode::open(episode.root.clone()).map_err(|error| ImprovementStoryError {
            code: error.code,
            field: error.field,
        })?;
        let has_passing_evaluation = episode
            .evaluations
            .iter()
            .any(|binding| binding.source_document["passed"].as_bool() == Some(true));
        let evaluation_state = if has_passing_evaluation {
            ImprovementEvaluationState::Passed
        } else if episode.evaluations.is_empty() {
            ImprovementEvaluationState::NotLinked
        } else {
            ImprovementEvaluationState::FailedOrInconclusive
        };
        if !episode.promotions.is_empty() && !has_passing_evaluation {
            return Err(error("promotion_without_passing_evaluation", "promotions"));
        }
        let promotion_state = if episode.promotions.is_empty() {
            ImprovementPromotionState::NotLinked
        } else {
            ImprovementPromotionState::Promoted
        };
        if let Some(successor) = &episode.successor {
            let source_promotion_id = successor.source_document["promotion_id"]
                .as_str()
                .and_then(|value| Uuid::parse_str(value).ok())
                .ok_or_else(|| error("invalid_successor_evidence", "successor.source_document"))?;
            if !episode.promotions.iter().any(|promotion| {
                promotion.promoted_skill_id == successor.promoted_skill_id
                    && promotion.source_promotion_id == source_promotion_id
            }) {
                return Err(error("successor_without_matching_promotion", "successor"));
            }
        }
        let successor_state = if episode.successor.is_some() {
            ImprovementSuccessorState::Observed
        } else {
            ImprovementSuccessorState::NotLinked
        };
        let learning_loop_closed = episode.successor.is_some();
        Ok(Self {
            schema: IMPROVEMENT_STORY_SCHEMA.into(),
            episode,
            evaluation_state,
            promotion_state,
            successor_state,
            learning_loop_closed,
            has_promotion_authority: false,
        })
    }
}

fn error(code: &'static str, field: &'static str) -> ImprovementStoryError {
    ImprovementStoryError { code, field }
}
