//! Transport-independent decision-episode domain module.
//!
//! A recommendation is evidence about a possible choice. It is never execution
//! authority. Adapters may persist emitted events and expose the snapshot, but
//! they must use a separate governed action path to cause an external effect.

use std::collections::BTreeSet;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const DECISION_EPISODE_SCHEMA: &str = "hsm.company_os.decision_episode.v1";

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DecisionAlternative {
    pub key: String,
    pub label: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutcomeDirection {
    Increase,
    Decrease,
    AtLeast,
    AtMost,
    Target,
    Observe,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ExpectedOutcomeTarget {
    pub canonical_value: String,
    pub unit: String,
    pub currency: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ExpectedOutcome {
    pub metric: String,
    pub direction: OutcomeDirection,
    pub target: Option<ExpectedOutcomeTarget>,
    pub evaluation_note: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OpenDecision {
    pub episode_id: Uuid,
    pub company_id: Uuid,
    pub task_id: Option<Uuid>,
    pub goal_id: Option<Uuid>,
    pub dri_ref: String,
    pub opened_by: String,
    pub question: String,
    pub objective: String,
    pub expected_outcomes: Vec<ExpectedOutcome>,
    pub alternatives: Vec<DecisionAlternative>,
    pub context_digest: String,
    pub policy_version: String,
    pub policy_digest: String,
    pub outcome_horizon_at: DateTime<Utc>,
    pub opened_at: DateTime<Utc>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Recommendation {
    pub option_key: String,
    pub rationale: String,
    pub confidence: f64,
    pub evidence_refs: Vec<String>,
    pub recommended_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_provenance: Option<RecommendationModelProvenance>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecommendationModelProvenance {
    pub provider: String,
    pub requested_model: String,
    pub reported_model: Option<String>,
    /// Immutable checkpoint identity supplied by the provider, when available.
    pub checkpoint: Option<String>,
    pub provider_thread_id: String,
    pub inference_receipt_id: Uuid,
    pub input_digest: String,
    pub output_digest: String,
}

impl RecommendationModelProvenance {
    fn is_valid(&self) -> bool {
        let non_empty = |value: &str| !value.trim().is_empty();
        non_empty(&self.provider)
            && non_empty(&self.requested_model)
            && self.reported_model.as_deref().is_none_or(non_empty)
            && self.checkpoint.as_deref().is_none_or(non_empty)
            && non_empty(&self.provider_thread_id)
            && !self.inference_receipt_id.is_nil()
            && valid_digest(&self.input_digest)
            && valid_digest(&self.output_digest)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InterventionKind {
    Confirm,
    Override,
    Modify,
    Defer,
    Reject,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InterventionReasonCode {
    MissingContext,
    ConstraintChanged,
    RiskJudgment,
    ValueJudgment,
    PolicyException,
    ModelError,
    Other,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct MissingContext {
    pub key: String,
    pub detail: String,
    pub evidence_ref: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HumanIntervention {
    pub kind: InterventionKind,
    pub selected_option_key: Option<String>,
    pub actor_ref: String,
    pub rationale: String,
    pub reason_codes: Vec<InterventionReasonCode>,
    pub missing_context: Vec<MissingContext>,
    pub evidence_refs: Vec<String>,
    pub intervened_at: DateTime<Utc>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecisionMode {
    Automated,
    Human,
    Hybrid,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutcomeStatus {
    Preliminary,
    Mature,
    Censored,
    Unknown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProvenanceClass {
    Observed,
    OperatorSupplied,
    Estimated,
    Derived,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutcomeUnknownReason {
    NotObserved,
    NotSettled,
    NotApplicable,
    Withheld,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum OutcomeValue {
    Known {
        canonical_value: String,
        unit: String,
        currency: Option<String>,
        provenance: ProvenanceClass,
    },
    Unknown {
        reason: OutcomeUnknownReason,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct OutcomeMeasure {
    pub metric: String,
    pub value: OutcomeValue,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OutcomeComparison {
    NotEstablished,
    Baseline { baseline_ref: String },
    Experiment { experiment_ref: String },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct OutcomeObservation {
    pub observation_id: Uuid,
    pub status: OutcomeStatus,
    pub summary: String,
    pub measures: Vec<OutcomeMeasure>,
    pub comparison: OutcomeComparison,
    pub evidence_refs: Vec<String>,
    pub observed_at: DateTime<Utc>,
    pub as_of: DateTime<Utc>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct LearningProposal {
    pub proposal_id: Uuid,
    pub target_policy_ref: String,
    pub hypothesis: String,
    pub change_summary: String,
    pub evidence_refs: Vec<String>,
    pub proposed_at: DateTime<Utc>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LearningActivationStatus {
    Proposed,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct LearningProposalSnapshot {
    pub proposal_id: Uuid,
    pub target_policy_ref: String,
    pub hypothesis: String,
    pub change_summary: String,
    pub evidence_refs: Vec<String>,
    pub proposed_at: DateTime<Utc>,
    /// Decision episodes may propose learning, but activation belongs to an
    /// existing governed promotion module.
    pub activation_status: LearningActivationStatus,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "command", content = "body", rename_all = "snake_case")]
pub enum DecisionCommand {
    RecordRecommendation(Recommendation),
    RecordHumanIntervention(HumanIntervention),
    Resolve(DecisionResolution),
    ObserveOutcome(OutcomeObservation),
    ProposeLearning(LearningProposal),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "body", rename_all = "snake_case")]
pub enum DecisionEvent {
    RecommendationRecorded(Recommendation),
    HumanInterventionRecorded(HumanIntervention),
    DecisionResolved(DecisionResolution),
    OutcomeObserved(OutcomeObservation),
    LearningProposed(LearningProposal),
}

impl DecisionEvent {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::RecommendationRecorded(_) => "recommendation_recorded",
            Self::HumanInterventionRecorded(_) => "human_intervention_recorded",
            Self::DecisionResolved(_) => "decision_resolved",
            Self::OutcomeObserved(_) => "outcome_observed",
            Self::LearningProposed(_) => "learning_proposed",
        }
    }
}

/// Versioned transport and persistence document shared by adapters.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionEpisodeDocumentV1 {
    pub schema: String,
    pub open: OpenDecision,
    pub events: Vec<DecisionEvent>,
}

impl DecisionEpisodeDocumentV1 {
    pub fn try_new(
        open: OpenDecision,
        events: Vec<DecisionEvent>,
    ) -> Result<Self, DecisionEpisodeError> {
        DecisionEpisode::replay(open.clone(), events.clone())?;
        Ok(Self {
            schema: DECISION_EPISODE_SCHEMA.into(),
            open,
            events,
        })
    }

    pub fn replay(&self) -> Result<DecisionEpisode, DecisionEpisodeError> {
        if self.schema != DECISION_EPISODE_SCHEMA {
            return Err(error("unsupported_schema", "schema"));
        }
        DecisionEpisode::replay(self.open.clone(), self.events.clone())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DecisionResolution {
    pub option_key: String,
    pub mode: DecisionMode,
    pub decided_by: String,
    /// Evidence that the actor was authorized to resolve the choice. This is
    /// never itself executable authority.
    pub authority_ref: String,
    pub decided_at: DateTime<Utc>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DecisionEpisodeSnapshot {
    pub episode_id: Uuid,
    pub company_id: Uuid,
    pub task_id: Option<Uuid>,
    pub goal_id: Option<Uuid>,
    pub dri_ref: String,
    pub expected_outcomes: Vec<ExpectedOutcome>,
    pub recommended_option_key: Option<String>,
    pub resolution: Option<DecisionResolution>,
    pub intervention_count: usize,
    pub latest_intervention: Option<HumanIntervention>,
    pub mature_outcome_count: usize,
    pub learning_proposals: Vec<LearningProposalSnapshot>,
    /// Always false. A decision episode is evidence, not an execution grant.
    pub has_execution_authority: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DecisionEpisodeError {
    pub code: &'static str,
    pub field: &'static str,
}

#[derive(Clone, Debug)]
pub struct DecisionEpisode {
    open: OpenDecision,
    recommendation: Option<Recommendation>,
    interventions: Vec<HumanIntervention>,
    resolution: Option<DecisionResolution>,
    outcomes: Vec<OutcomeObservation>,
    learning_proposals: Vec<LearningProposal>,
}

impl DecisionEpisode {
    pub fn open(input: OpenDecision) -> Result<Self, DecisionEpisodeError> {
        if input.episode_id.is_nil() || input.company_id.is_nil() {
            return Err(error("invalid_identity", "episode_id_or_company_id"));
        }
        if input.task_id.is_some_and(|id| id.is_nil())
            || input.goal_id.is_some_and(|id| id.is_nil())
        {
            return Err(error("invalid_identity", "task_id_or_goal_id"));
        }
        if input.question.trim().is_empty()
            || input.objective.trim().is_empty()
            || input.dri_ref.trim().is_empty()
            || input.opened_by.trim().is_empty()
            || input.policy_version.trim().is_empty()
        {
            return Err(error("required_field_empty", "open_decision"));
        }
        if !valid_digest(&input.context_digest) || !valid_digest(&input.policy_digest) {
            return Err(error("invalid_digest", "context_or_policy_digest"));
        }
        if input.outcome_horizon_at <= input.opened_at {
            return Err(error("invalid_outcome_horizon", "outcome_horizon_at"));
        }
        if input.expected_outcomes.is_empty() {
            return Err(error("expected_outcome_required", "expected_outcomes"));
        }
        let mut outcome_metrics = BTreeSet::new();
        for expected in &input.expected_outcomes {
            if expected.metric.trim().is_empty() || expected.evaluation_note.trim().is_empty() {
                return Err(error("required_field_empty", "expected_outcomes"));
            }
            if !outcome_metrics.insert(expected.metric.as_str()) {
                return Err(error(
                    "duplicate_outcome_metric",
                    "expected_outcomes.metric",
                ));
            }
        }
        if input.alternatives.len() < 2 {
            return Err(error("alternatives_required", "alternatives"));
        }
        let mut keys = BTreeSet::new();
        for alternative in &input.alternatives {
            if alternative.key.trim().is_empty() || alternative.label.trim().is_empty() {
                return Err(error("required_field_empty", "alternatives"));
            }
            if !keys.insert(alternative.key.as_str()) {
                return Err(error("duplicate_option_key", "alternatives.key"));
            }
        }
        Ok(Self {
            open: input,
            recommendation: None,
            interventions: Vec::new(),
            resolution: None,
            outcomes: Vec::new(),
            learning_proposals: Vec::new(),
        })
    }

    /// Rebuild the episode through the same interface used for live commands.
    /// Invalid or out-of-order persisted events therefore fail closed instead
    /// of creating a state that live callers could never produce.
    pub fn replay(
        input: OpenDecision,
        events: impl IntoIterator<Item = DecisionEvent>,
    ) -> Result<Self, DecisionEpisodeError> {
        let mut episode = Self::open(input)?;
        for event in events {
            let command = match event {
                DecisionEvent::RecommendationRecorded(value) => {
                    DecisionCommand::RecordRecommendation(value)
                }
                DecisionEvent::HumanInterventionRecorded(value) => {
                    DecisionCommand::RecordHumanIntervention(value)
                }
                DecisionEvent::DecisionResolved(value) => DecisionCommand::Resolve(value),
                DecisionEvent::OutcomeObserved(value) => DecisionCommand::ObserveOutcome(value),
                DecisionEvent::LearningProposed(value) => DecisionCommand::ProposeLearning(value),
            };
            episode = episode.handle(command)?.0;
        }
        Ok(episode)
    }

    pub fn handle(
        mut self,
        command: DecisionCommand,
    ) -> Result<(Self, DecisionEvent), DecisionEpisodeError> {
        match command {
            DecisionCommand::RecordRecommendation(recommendation) => {
                if self.resolution.is_some() {
                    return Err(error("decision_already_resolved", "recommendation"));
                }
                if !self.option_exists(&recommendation.option_key) {
                    return Err(error("unknown_option", "recommendation.option_key"));
                }
                if recommendation.rationale.trim().is_empty()
                    || recommendation.evidence_refs.is_empty()
                {
                    return Err(error("recommendation_evidence_required", "recommendation"));
                }
                if !recommendation.confidence.is_finite()
                    || !(0.0..=1.0).contains(&recommendation.confidence)
                {
                    return Err(error("invalid_confidence", "recommendation.confidence"));
                }
                if recommendation.recommended_at < self.open.opened_at {
                    return Err(error(
                        "invalid_recommendation_time",
                        "recommendation.recommended_at",
                    ));
                }
                if recommendation
                    .model_provenance
                    .as_ref()
                    .is_some_and(|provenance| !provenance.is_valid())
                {
                    return Err(error(
                        "invalid_model_provenance",
                        "recommendation.model_provenance",
                    ));
                }
                self.recommendation = Some(recommendation.clone());
                Ok((self, DecisionEvent::RecommendationRecorded(recommendation)))
            }
            DecisionCommand::RecordHumanIntervention(intervention) => {
                if intervention.rationale.trim().is_empty() || intervention.reason_codes.is_empty()
                {
                    return Err(DecisionEpisodeError {
                        code: "intervention_reason_required",
                        field: "rationale_or_reason_codes",
                    });
                }
                self.validate_intervention_option(&intervention)?;
                self.interventions.push(intervention.clone());
                Ok((self, DecisionEvent::HumanInterventionRecorded(intervention)))
            }
            DecisionCommand::Resolve(resolution) => {
                if self.resolution.is_some() {
                    return Err(DecisionEpisodeError {
                        code: "decision_already_resolved",
                        field: "resolution",
                    });
                }
                if !self.option_exists(&resolution.option_key) {
                    return Err(DecisionEpisodeError {
                        code: "unknown_option",
                        field: "resolution.option_key",
                    });
                }
                if resolution.mode == DecisionMode::Automated
                    && self
                        .recommendation
                        .as_ref()
                        .map(|recommendation| recommendation.option_key.as_str())
                        != Some(resolution.option_key.as_str())
                {
                    return Err(DecisionEpisodeError {
                        code: "automated_resolution_must_match_recommendation",
                        field: "resolution.option_key",
                    });
                }
                if matches!(resolution.mode, DecisionMode::Human | DecisionMode::Hybrid)
                    && !self.interventions.iter().any(|intervention| {
                        intervention.selected_option_key.as_deref()
                            == Some(resolution.option_key.as_str())
                    })
                {
                    return Err(DecisionEpisodeError {
                        code: "human_resolution_requires_intervention",
                        field: "resolution.option_key",
                    });
                }
                self.resolution = Some(resolution.clone());
                Ok((self, DecisionEvent::DecisionResolved(resolution)))
            }
            DecisionCommand::ObserveOutcome(outcome) => {
                let Some(resolution) = self.resolution.as_ref() else {
                    return Err(DecisionEpisodeError {
                        code: "resolution_required",
                        field: "outcome",
                    });
                };
                if outcome.observation_id.is_nil()
                    || outcome.summary.trim().is_empty()
                    || outcome.measures.is_empty()
                    || outcome.evidence_refs.is_empty()
                {
                    return Err(DecisionEpisodeError {
                        code: "outcome_evidence_required",
                        field: "outcome",
                    });
                }
                self.validate_outcome_measures(&outcome)?;
                if outcome.observed_at < resolution.decided_at
                    || outcome.as_of < outcome.observed_at
                {
                    return Err(DecisionEpisodeError {
                        code: "invalid_outcome_time",
                        field: "outcome.observed_at",
                    });
                }
                if outcome.status == OutcomeStatus::Mature
                    && outcome.as_of < self.open.outcome_horizon_at
                {
                    return Err(DecisionEpisodeError {
                        code: "outcome_horizon_not_reached",
                        field: "outcome.as_of",
                    });
                }
                self.outcomes.push(outcome.clone());
                Ok((self, DecisionEvent::OutcomeObserved(outcome)))
            }
            DecisionCommand::ProposeLearning(proposal) => {
                if !self
                    .outcomes
                    .iter()
                    .any(|outcome| outcome.status == OutcomeStatus::Mature)
                {
                    return Err(DecisionEpisodeError {
                        code: "mature_outcome_required",
                        field: "learning_proposal",
                    });
                }
                if proposal.proposal_id.is_nil()
                    || proposal.target_policy_ref.trim().is_empty()
                    || proposal.hypothesis.trim().is_empty()
                    || proposal.change_summary.trim().is_empty()
                    || proposal.evidence_refs.is_empty()
                {
                    return Err(DecisionEpisodeError {
                        code: "learning_evidence_required",
                        field: "learning_proposal",
                    });
                }
                self.learning_proposals.push(proposal.clone());
                Ok((self, DecisionEvent::LearningProposed(proposal)))
            }
        }
    }

    pub fn snapshot(&self) -> DecisionEpisodeSnapshot {
        DecisionEpisodeSnapshot {
            episode_id: self.open.episode_id,
            company_id: self.open.company_id,
            task_id: self.open.task_id,
            goal_id: self.open.goal_id,
            dri_ref: self.open.dri_ref.clone(),
            expected_outcomes: self.open.expected_outcomes.clone(),
            recommended_option_key: self
                .recommendation
                .as_ref()
                .map(|recommendation| recommendation.option_key.clone()),
            resolution: self.resolution.clone(),
            intervention_count: self.interventions.len(),
            latest_intervention: self.interventions.last().cloned(),
            mature_outcome_count: self
                .outcomes
                .iter()
                .filter(|outcome| outcome.status == OutcomeStatus::Mature)
                .count(),
            learning_proposals: self
                .learning_proposals
                .iter()
                .map(|proposal| LearningProposalSnapshot {
                    proposal_id: proposal.proposal_id,
                    target_policy_ref: proposal.target_policy_ref.clone(),
                    hypothesis: proposal.hypothesis.clone(),
                    change_summary: proposal.change_summary.clone(),
                    evidence_refs: proposal.evidence_refs.clone(),
                    proposed_at: proposal.proposed_at,
                    activation_status: LearningActivationStatus::Proposed,
                })
                .collect(),
            has_execution_authority: false,
        }
    }

    fn option_exists(&self, option_key: &str) -> bool {
        self.open
            .alternatives
            .iter()
            .any(|alternative| alternative.key == option_key)
    }

    fn validate_intervention_option(
        &self,
        intervention: &HumanIntervention,
    ) -> Result<(), DecisionEpisodeError> {
        if intervention
            .selected_option_key
            .as_deref()
            .is_some_and(|option_key| !self.option_exists(option_key))
        {
            return Err(error("unknown_option", "selected_option_key"));
        }
        Ok(())
    }

    fn validate_outcome_measures(
        &self,
        outcome: &OutcomeObservation,
    ) -> Result<(), DecisionEpisodeError> {
        let mut observed_metrics = BTreeSet::new();
        for measure in &outcome.measures {
            let was_declared = self
                .open
                .expected_outcomes
                .iter()
                .any(|expected| expected.metric == measure.metric);
            if !was_declared {
                return Err(error(
                    "outcome_metric_not_predeclared",
                    "outcome.measures.metric",
                ));
            }
            if !observed_metrics.insert(measure.metric.as_str()) {
                return Err(error("duplicate_outcome_metric", "outcome.measures.metric"));
            }
        }
        Ok(())
    }
}

fn error(code: &'static str, field: &'static str) -> DecisionEpisodeError {
    DecisionEpisodeError { code, field }
}

fn valid_digest(value: &str) -> bool {
    value.strip_prefix("sha256:").is_some_and(|digest| {
        digest.len() == 64 && digest.bytes().all(|byte| byte.is_ascii_hexdigit())
    })
}
