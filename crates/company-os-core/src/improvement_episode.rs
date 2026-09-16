//! Transport-independent Improvement Episode domain.
//!
//! An Improvement Episode seals the learning source, protected evaluator, and
//! resource budget for one attempt to turn an observed decision outcome into
//! a persistent successor change. It is evidence about improvement; it never
//! grants promotion or runtime authority.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const IMPROVEMENT_EPISODE_SCHEMA: &str = "hsm.company_os.improvement_episode.v1";

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProtectedEvaluator {
    pub evaluator_ref: String,
    pub evaluator_version: String,
    pub evaluator_digest: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImprovementBudget {
    pub max_trials: u32,
    pub max_spend_microunits: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImprovementEpisodeRoot {
    pub episode_id: Uuid,
    pub company_id: Uuid,
    pub source_decision_episode_id: Uuid,
    pub source_outcome_observation_id: Uuid,
    pub learning_proposal_id: Uuid,
    pub evaluator: ProtectedEvaluator,
    pub budget: ImprovementBudget,
    pub opened_by: String,
    pub opened_at: DateTime<Utc>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ImprovementEpisodeSnapshot {
    pub episode_id: Uuid,
    pub company_id: Uuid,
    pub source_decision_episode_id: Uuid,
    pub source_outcome_observation_id: Uuid,
    pub learning_proposal_id: Uuid,
    pub evaluator: ProtectedEvaluator,
    pub budget: ImprovementBudget,
    /// Always false. Promotion belongs to the existing governed promotion
    /// modules and cannot be manufactured by this evidence object.
    pub has_promotion_authority: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ImprovementEpisodeError {
    pub code: &'static str,
    pub field: &'static str,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ImprovementEpisode {
    root: ImprovementEpisodeRoot,
}

impl ImprovementEpisode {
    pub fn open(root: ImprovementEpisodeRoot) -> Result<Self, ImprovementEpisodeError> {
        if root.episode_id.is_nil()
            || root.company_id.is_nil()
            || root.source_decision_episode_id.is_nil()
            || root.source_outcome_observation_id.is_nil()
            || root.learning_proposal_id.is_nil()
        {
            return Err(error("invalid_identity", "improvement_episode_identity"));
        }
        if root.opened_by.trim().is_empty()
            || root.evaluator.evaluator_ref.trim().is_empty()
            || root.evaluator.evaluator_version.trim().is_empty()
        {
            return Err(error("required_field_empty", "improvement_episode"));
        }
        if !valid_digest(&root.evaluator.evaluator_digest) {
            return Err(error(
                "invalid_evaluator_digest",
                "evaluator.evaluator_digest",
            ));
        }
        if root.budget.max_trials == 0 || root.budget.max_spend_microunits == 0 {
            return Err(error("invalid_improvement_budget", "budget"));
        }
        Ok(Self { root })
    }

    pub fn root(&self) -> &ImprovementEpisodeRoot {
        &self.root
    }

    pub fn snapshot(&self) -> ImprovementEpisodeSnapshot {
        ImprovementEpisodeSnapshot {
            episode_id: self.root.episode_id,
            company_id: self.root.company_id,
            source_decision_episode_id: self.root.source_decision_episode_id,
            source_outcome_observation_id: self.root.source_outcome_observation_id,
            learning_proposal_id: self.root.learning_proposal_id,
            evaluator: self.root.evaluator.clone(),
            budget: self.root.budget.clone(),
            has_promotion_authority: false,
        }
    }
}

pub fn valid_digest(value: &str) -> bool {
    value.len() == 71
        && value.starts_with("sha256:")
        && value[7..].bytes().all(|byte| byte.is_ascii_hexdigit())
        && value[7..].bytes().all(|byte| !byte.is_ascii_uppercase())
}

fn error(code: &'static str, field: &'static str) -> ImprovementEpisodeError {
    ImprovementEpisodeError { code, field }
}
