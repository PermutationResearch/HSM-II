//! Surface-neutral request contracts for decision-episode transports.

use std::collections::BTreeMap;

use company_os_core::decision_episode::{
    DecisionCommand, DecisionEpisodeDocumentV1, DecisionEpisodeError, DecisionEvent,
    DecisionResolution, HumanIntervention, LearningProposalSnapshot, OpenDecision,
    OutcomeObservation, OutcomeStatus, Recommendation,
};
use company_os_core::decision_episode_store::{
    DecisionExecutionBindingRecord, DecisionExecutionSourceKind, DecisionOutcomeRequestRecord,
    DecisionSettlementBindingRecord, DecisionSettlementDisposition,
};
use serde::{Deserialize, Serialize};

pub const DECISION_STORY_SCHEMA: &str = "hsm.company_os.decision_story.v1";
pub const OUTCOME_EVIDENCE_REQUEST_SCHEMA: &str =
    "hsm.company_os.decision_outcome_evidence_request.v1";

/// Validate caller-supplied observation clocks against adapter-owned time.
/// The domain remains replay-deterministic; live transports call this before
/// accepting an observation so a future `as_of` cannot mature an outcome now.
pub fn outcome_observation_is_not_future(
    observation: &OutcomeObservation,
    now: chrono::DateTime<chrono::Utc>,
) -> bool {
    observation.observed_at <= now && observation.as_of <= now
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateDecisionEpisodeRequest {
    pub decision_key: String,
    pub open: OpenDecision,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionEpisodeCommandRequest {
    pub command: DecisionCommand,
    #[serde(default)]
    pub learning_influence_episode_ids: Vec<uuid::Uuid>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ObserveDecisionOutcomeRequest {
    pub observation: OutcomeObservation,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_retrieval_use: Option<VerifyMemoryRetrievalUse>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerifyMemoryRetrievalUse {
    pub inference_receipt_id: uuid::Uuid,
    pub terminal_receipt_id: uuid::Uuid,
    pub memory_id: uuid::Uuid,
    pub version: i32,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BindDecisionExecutionRequest {
    pub source_kind: DecisionExecutionSourceKind,
    pub source_execution_id: uuid::Uuid,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BindDecisionSettlementRequest {
    pub execution_binding_id: uuid::Uuid,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct MaterializeOutcomeRequestsRequest {
    pub limit: Option<u16>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutcomeEvidenceRequestStatus {
    AwaitingEvidence,
    Preliminary,
    Unknown,
    Satisfied,
    Censored,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OutcomeEvidenceRequestV1 {
    pub schema: String,
    pub record: DecisionOutcomeRequestRecord,
    pub status: OutcomeEvidenceRequestStatus,
}

impl From<DecisionOutcomeRequestRecord> for OutcomeEvidenceRequestV1 {
    fn from(record: DecisionOutcomeRequestRecord) -> Self {
        let status = match record.latest_outcome.as_ref().map(|outcome| outcome.status) {
            None => OutcomeEvidenceRequestStatus::AwaitingEvidence,
            Some(OutcomeStatus::Preliminary) => OutcomeEvidenceRequestStatus::Preliminary,
            Some(OutcomeStatus::Unknown) => OutcomeEvidenceRequestStatus::Unknown,
            Some(OutcomeStatus::Mature) => OutcomeEvidenceRequestStatus::Satisfied,
            Some(OutcomeStatus::Censored) => OutcomeEvidenceRequestStatus::Censored,
        };
        Self {
            schema: OUTCOME_EVIDENCE_REQUEST_SCHEMA.into(),
            record,
            status,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecisionExecutionLinkState {
    NotLinked,
    Linked,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecisionSettlementLinkState {
    NotLinked,
    Committed,
    Failed,
    Unknown,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DecisionExecutionProjectionV1 {
    pub state: DecisionExecutionLinkState,
    pub bindings: Vec<DecisionExecutionBindingRecord>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DecisionSettlementProjectionV1 {
    pub state: DecisionSettlementLinkState,
    pub bindings: Vec<DecisionSettlementBindingRecord>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DecisionStoryV1 {
    pub schema: String,
    pub decision_key: String,
    pub open: OpenDecision,
    pub recommendations: Vec<Recommendation>,
    pub interventions: Vec<HumanIntervention>,
    pub resolution: Option<DecisionResolution>,
    pub execution: DecisionExecutionProjectionV1,
    pub settlement: DecisionSettlementProjectionV1,
    pub outcomes: Vec<OutcomeObservation>,
    pub outcome_evidence_request: Option<OutcomeEvidenceRequestV1>,
    pub learning_proposals: Vec<LearningProposalSnapshot>,
    pub has_execution_authority: bool,
}

impl DecisionStoryV1 {
    pub fn try_from_document(
        decision_key: String,
        document: DecisionEpisodeDocumentV1,
        outcome_evidence_request: Option<OutcomeEvidenceRequestV1>,
    ) -> Result<Self, DecisionEpisodeError> {
        Self::try_from_evidence(
            decision_key,
            document,
            outcome_evidence_request,
            Vec::new(),
            Vec::new(),
        )
    }

    pub fn try_from_evidence(
        decision_key: String,
        document: DecisionEpisodeDocumentV1,
        outcome_evidence_request: Option<OutcomeEvidenceRequestV1>,
        execution_bindings: Vec<DecisionExecutionBindingRecord>,
        settlement_bindings: Vec<DecisionSettlementBindingRecord>,
    ) -> Result<Self, DecisionEpisodeError> {
        let replayed = document.replay()?;
        let snapshot = replayed.snapshot();
        if outcome_evidence_request.as_ref().is_some_and(|request| {
            request.record.company_id != document.open.company_id
                || request.record.episode_id != document.open.episode_id
                || request.record.decision_key != decision_key
        }) {
            return Err(DecisionEpisodeError {
                code: "outcome_request_story_mismatch",
                field: "outcome_evidence_request",
            });
        }
        if execution_bindings.iter().any(|binding| {
            binding.company_id != document.open.company_id
                || binding.episode_id != document.open.episode_id
        }) {
            return Err(DecisionEpisodeError {
                code: "execution_binding_story_mismatch",
                field: "execution_bindings",
            });
        }
        if settlement_bindings.iter().any(|binding| {
            binding.company_id != document.open.company_id
                || binding.episode_id != document.open.episode_id
                || !execution_bindings
                    .iter()
                    .any(|execution| execution.binding_id == binding.execution_binding_id)
        }) {
            return Err(DecisionEpisodeError {
                code: "settlement_binding_story_mismatch",
                field: "settlement_bindings",
            });
        }
        let mut recommendations = Vec::new();
        let mut interventions = Vec::new();
        let mut resolution = None;
        let mut outcomes = Vec::new();
        for event in &document.events {
            match event {
                DecisionEvent::RecommendationRecorded(value) => recommendations.push(value.clone()),
                DecisionEvent::HumanInterventionRecorded(value) => {
                    interventions.push(value.clone())
                }
                DecisionEvent::DecisionResolved(value) => resolution = Some(value.clone()),
                DecisionEvent::OutcomeObserved(value) => outcomes.push(value.clone()),
                DecisionEvent::LearningProposed(_) => {}
            }
        }
        let execution_state = if execution_bindings.is_empty() {
            DecisionExecutionLinkState::NotLinked
        } else {
            DecisionExecutionLinkState::Linked
        };
        let settlement_state = settlement_state(&settlement_bindings);
        Ok(Self {
            schema: DECISION_STORY_SCHEMA.into(),
            decision_key,
            open: document.open,
            recommendations,
            interventions,
            resolution,
            execution: DecisionExecutionProjectionV1 {
                state: execution_state,
                bindings: execution_bindings,
            },
            settlement: DecisionSettlementProjectionV1 {
                state: settlement_state,
                bindings: settlement_bindings,
            },
            outcomes,
            outcome_evidence_request,
            learning_proposals: snapshot.learning_proposals,
            has_execution_authority: false,
        })
    }
}

fn settlement_state(bindings: &[DecisionSettlementBindingRecord]) -> DecisionSettlementLinkState {
    if bindings.is_empty() {
        return DecisionSettlementLinkState::NotLinked;
    }
    let mut latest = BTreeMap::new();
    for binding in bindings {
        let entry = latest
            .entry(binding.execution_binding_id)
            .or_insert((binding.source_version, binding.disposition));
        if binding.source_version > entry.0 {
            *entry = (binding.source_version, binding.disposition);
        }
    }
    let mut dispositions = latest.values().map(|(_, disposition)| *disposition);
    let first = dispositions
        .next()
        .expect("non-empty settlement bindings produce at least one latest disposition");
    if first == DecisionSettlementDisposition::Unknown
        || dispositions.any(|disposition| disposition != first)
    {
        return DecisionSettlementLinkState::Unknown;
    }
    match first {
        DecisionSettlementDisposition::Committed => DecisionSettlementLinkState::Committed,
        DecisionSettlementDisposition::Failed => DecisionSettlementLinkState::Failed,
        DecisionSettlementDisposition::Unknown => DecisionSettlementLinkState::Unknown,
    }
}
