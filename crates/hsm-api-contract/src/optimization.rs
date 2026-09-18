//! Transport-neutral optimization capability contracts.
//!
//! Company OS owns this envelope. Optimizers such as GEPA and DSPy are
//! providers behind it; callers do not need to know their process model or
//! implementation language.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const OPTIMIZE_REQUEST_SCHEMA: &str = "hsm.optimizer.optimize_request.v1";
pub const OPTIMIZE_RESPONSE_SCHEMA: &str = "hsm.optimizer.optimize_response.v1";
pub const OPTIMIZATION_RECEIPT_SCHEMA: &str = "hsm.optimizer.receipt.v1";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OptimizeRequest {
    pub schema: String,
    pub artifact: OptimizationArtifact,
    pub objective: OptimizationObjective,
    pub evaluator: OptimizationEvaluator,
    #[serde(default)]
    pub constraints: OptimizationConstraints,
    #[serde(default)]
    pub metadata: Value,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OptimizationArtifact {
    pub id: String,
    pub kind: String,
    pub content: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default)]
    pub provenance: Value,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OptimizationObjective {
    pub description: String,
    pub dimensions: Vec<ObjectiveDimension>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ObjectiveDimension {
    pub id: String,
    pub description: String,
    #[serde(default)]
    pub direction: OptimizationDirection,
    #[serde(default = "default_weight")]
    pub weight: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OptimizationDirection {
    #[default]
    Maximize,
    Minimize,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OptimizationEvaluator {
    pub id: String,
    pub version: String,
    pub kind: String,
    pub metrics: Vec<EvaluatorMetric>,
    #[serde(default)]
    pub config: Value,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EvaluatorMetric {
    pub objective_id: String,
    pub adapter: String,
    #[serde(default)]
    pub config: Value,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OptimizationConstraints {
    #[serde(default = "default_max_iterations")]
    pub max_iterations: u32,
    #[serde(default = "default_population_size")]
    pub population_size: u32,
    #[serde(default = "default_max_candidates")]
    pub max_candidates: u32,
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_cost_microunits: Option<u64>,
    #[serde(default)]
    pub allow_external_network: bool,
    #[serde(default)]
    pub mutation_operators: Vec<String>,
    #[serde(default)]
    pub promotion_policy: OptimizationPromotionPolicy,
}

impl Default for OptimizationConstraints {
    fn default() -> Self {
        Self {
            max_iterations: default_max_iterations(),
            population_size: default_population_size(),
            max_candidates: default_max_candidates(),
            timeout_ms: default_timeout_ms(),
            max_cost_microunits: None,
            allow_external_network: false,
            mutation_operators: Vec::new(),
            promotion_policy: OptimizationPromotionPolicy::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OptimizationPromotionPolicy {
    None,
    #[default]
    ProposalOnly,
    RequireApproval,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OptimizeResponse {
    pub schema: String,
    pub optimizer: OptimizerIdentity,
    pub candidates: Vec<OptimizationCandidate>,
    #[serde(default)]
    pub pareto_front: Vec<String>,
    #[serde(default)]
    pub lineage: Vec<OptimizationLineageNode>,
    pub receipts: Vec<OptimizationReceipt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recommendation: Option<OptimizationRecommendation>,
    pub terminal_outcome: OptimizationTerminalOutcome,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OptimizerIdentity {
    pub id: String,
    pub version: String,
    pub strategy: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OptimizationCandidate {
    pub id: String,
    pub rank: u32,
    pub artifact: OptimizationArtifact,
    pub scores: Vec<OptimizationScore>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aggregate_score: Option<f64>,
    #[serde(default = "default_true")]
    pub constraints_satisfied: bool,
    #[serde(default)]
    pub feedback: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OptimizationScore {
    pub objective_id: String,
    pub value: f64,
    #[serde(default)]
    pub evidence: Value,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OptimizationLineageNode {
    pub candidate_id: String,
    pub generation: u32,
    #[serde(default)]
    pub parent_ids: Vec<String>,
    pub operation: String,
    #[serde(default)]
    pub actionable_side_information: Value,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OptimizationReceipt {
    pub schema: String,
    pub id: String,
    pub kind: String,
    pub status: OptimizationReceiptStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_digest: Option<String>,
    #[serde(default)]
    pub evidence: Value,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OptimizationReceiptStatus {
    Recorded,
    Verified,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OptimizationRecommendation {
    pub decision: OptimizationRecommendationDecision,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate_id: Option<String>,
    pub rationale: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OptimizationRecommendationDecision {
    Propose,
    NoImprovement,
    ManualReview,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OptimizationTerminalOutcome {
    Success,
    NoImprovement,
    Failed,
    Cancelled,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OptimizationContractError {
    InvalidField { field: &'static str, reason: String },
    InvalidReference { field: &'static str, value: String },
}

impl std::fmt::Display for OptimizationContractError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidField { field, reason } => write!(f, "{field} {reason}"),
            Self::InvalidReference { field, value } => {
                write!(f, "{field} references unknown value '{value}'")
            }
        }
    }
}

impl std::error::Error for OptimizationContractError {}

impl OptimizeRequest {
    pub fn validate(&self) -> Result<(), OptimizationContractError> {
        if self.schema != OPTIMIZE_REQUEST_SCHEMA {
            return invalid("schema", format!("must be {OPTIMIZE_REQUEST_SCHEMA}"));
        }
        validate_artifact(&self.artifact)?;
        validate_text("objective.description", &self.objective.description)?;
        if self.objective.dimensions.is_empty() {
            return invalid(
                "objective.dimensions",
                "must contain at least one dimension",
            );
        }

        let mut dimension_ids = BTreeSet::new();
        for dimension in &self.objective.dimensions {
            validate_identifier("objective.dimensions[].id", &dimension.id)?;
            validate_text("objective.dimensions[].description", &dimension.description)?;
            if !dimension.weight.is_finite() || dimension.weight < 0.0 {
                return invalid(
                    "objective.dimensions[].weight",
                    "must be a finite non-negative number",
                );
            }
            if !dimension_ids.insert(dimension.id.as_str()) {
                return invalid("objective.dimensions[].id", "must be unique");
            }
        }
        if self
            .objective
            .dimensions
            .iter()
            .all(|item| item.weight == 0.0)
        {
            return invalid(
                "objective.dimensions[].weight",
                "must include at least one positive weight",
            );
        }

        validate_identifier("evaluator.id", &self.evaluator.id)?;
        validate_text("evaluator.version", &self.evaluator.version)?;
        validate_identifier("evaluator.kind", &self.evaluator.kind)?;
        if self.evaluator.metrics.is_empty() {
            return invalid("evaluator.metrics", "must contain at least one metric");
        }
        let mut evaluated_dimensions = BTreeSet::new();
        for metric in &self.evaluator.metrics {
            validate_identifier("evaluator.metrics[].objectiveId", &metric.objective_id)?;
            validate_identifier("evaluator.metrics[].adapter", &metric.adapter)?;
            if !dimension_ids.contains(metric.objective_id.as_str()) {
                return Err(OptimizationContractError::InvalidReference {
                    field: "evaluator.metrics[].objectiveId",
                    value: metric.objective_id.clone(),
                });
            }
            if !evaluated_dimensions.insert(metric.objective_id.as_str()) {
                return invalid(
                    "evaluator.metrics[].objectiveId",
                    "must map each objective at most once",
                );
            }
        }
        if evaluated_dimensions != dimension_ids {
            return invalid(
                "evaluator.metrics",
                "must map every objective dimension exactly once",
            );
        }

        validate_constraints(&self.constraints)
    }
}

impl OptimizeResponse {
    pub fn validate(&self) -> Result<(), OptimizationContractError> {
        if self.schema != OPTIMIZE_RESPONSE_SCHEMA {
            return invalid("schema", format!("must be {OPTIMIZE_RESPONSE_SCHEMA}"));
        }
        validate_identifier("optimizer.id", &self.optimizer.id)?;
        validate_text("optimizer.version", &self.optimizer.version)?;
        validate_identifier("optimizer.strategy", &self.optimizer.strategy)?;

        if matches!(
            self.terminal_outcome,
            OptimizationTerminalOutcome::Success | OptimizationTerminalOutcome::NoImprovement
        ) && self.candidates.is_empty()
        {
            return invalid(
                "candidates",
                "must not be empty for a successful or no-improvement outcome",
            );
        }

        let mut candidate_ids = BTreeSet::new();
        for (index, candidate) in self.candidates.iter().enumerate() {
            validate_identifier("candidates[].id", &candidate.id)?;
            if !candidate_ids.insert(candidate.id.as_str()) {
                return invalid("candidates[].id", "must be unique");
            }
            if candidate.rank as usize != index + 1 {
                return invalid(
                    "candidates[].rank",
                    "must be contiguous and ordered from one",
                );
            }
            validate_artifact(&candidate.artifact)?;
            if candidate.scores.is_empty() {
                return invalid("candidates[].scores", "must contain at least one score");
            }
            let mut score_ids = BTreeSet::new();
            for score in &candidate.scores {
                validate_identifier("candidates[].scores[].objectiveId", &score.objective_id)?;
                if !score.value.is_finite() {
                    return invalid("candidates[].scores[].value", "must be finite");
                }
                if !score_ids.insert(score.objective_id.as_str()) {
                    return invalid(
                        "candidates[].scores[].objectiveId",
                        "must be unique per candidate",
                    );
                }
            }
            if candidate
                .aggregate_score
                .is_some_and(|score| !score.is_finite())
            {
                return invalid("candidates[].aggregateScore", "must be finite");
            }
        }

        let mut pareto_ids = BTreeSet::new();
        for candidate_id in &self.pareto_front {
            if !candidate_ids.contains(candidate_id.as_str()) {
                return Err(OptimizationContractError::InvalidReference {
                    field: "paretoFront[]",
                    value: candidate_id.clone(),
                });
            }
            if !pareto_ids.insert(candidate_id.as_str()) {
                return invalid("paretoFront[]", "must be unique");
            }
        }
        if self.terminal_outcome == OptimizationTerminalOutcome::Success
            && self.pareto_front.is_empty()
        {
            return invalid("paretoFront", "must not be empty for a successful outcome");
        }

        let mut generations = BTreeMap::new();
        for node in &self.lineage {
            if !candidate_ids.contains(node.candidate_id.as_str()) {
                return Err(OptimizationContractError::InvalidReference {
                    field: "lineage[].candidateId",
                    value: node.candidate_id.clone(),
                });
            }
            validate_identifier("lineage[].operation", &node.operation)?;
            if generations
                .insert(node.candidate_id.as_str(), node.generation)
                .is_some()
            {
                return invalid("lineage[].candidateId", "must be unique");
            }
        }
        if generations.len() != candidate_ids.len() {
            return invalid(
                "lineage",
                "must contain exactly one node for every candidate",
            );
        }
        for node in &self.lineage {
            let mut parent_ids = BTreeSet::new();
            for parent_id in &node.parent_ids {
                let Some(parent_generation) = generations.get(parent_id.as_str()) else {
                    return Err(OptimizationContractError::InvalidReference {
                        field: "lineage[].parentIds[]",
                        value: parent_id.clone(),
                    });
                };
                if !parent_ids.insert(parent_id.as_str()) {
                    return invalid("lineage[].parentIds[]", "must be unique");
                }
                if *parent_generation >= node.generation {
                    return invalid(
                        "lineage[].parentIds[]",
                        "must refer to an earlier generation",
                    );
                }
            }
        }

        if self.receipts.is_empty() {
            return invalid("receipts", "must contain at least one receipt");
        }
        let mut receipt_ids = BTreeSet::new();
        for receipt in &self.receipts {
            if receipt.schema != OPTIMIZATION_RECEIPT_SCHEMA {
                return invalid(
                    "receipts[].schema",
                    format!("must be {OPTIMIZATION_RECEIPT_SCHEMA}"),
                );
            }
            validate_identifier("receipts[].id", &receipt.id)?;
            validate_identifier("receipts[].kind", &receipt.kind)?;
            if !receipt_ids.insert(receipt.id.as_str()) {
                return invalid("receipts[].id", "must be unique");
            }
            if let Some(candidate_id) = &receipt.candidate_id {
                if !candidate_ids.contains(candidate_id.as_str()) {
                    return Err(OptimizationContractError::InvalidReference {
                        field: "receipts[].candidateId",
                        value: candidate_id.clone(),
                    });
                }
            }
            for digest in [&receipt.request_digest, &receipt.output_digest]
                .into_iter()
                .flatten()
            {
                if !is_sha256_digest(digest) {
                    return invalid(
                        "receipts[].requestDigest/outputDigest",
                        "must use sha256:<64 lowercase-or-uppercase hex> format",
                    );
                }
            }
        }

        if let Some(recommendation) = &self.recommendation {
            validate_text("recommendation.rationale", &recommendation.rationale)?;
            if let Some(candidate_id) = &recommendation.candidate_id {
                if !candidate_ids.contains(candidate_id.as_str()) {
                    return Err(OptimizationContractError::InvalidReference {
                        field: "recommendation.candidateId",
                        value: candidate_id.clone(),
                    });
                }
            }
            if recommendation.decision == OptimizationRecommendationDecision::Propose
                && recommendation.candidate_id.is_none()
            {
                return invalid(
                    "recommendation.candidateId",
                    "is required when decision is propose",
                );
            }
        } else if self.terminal_outcome == OptimizationTerminalOutcome::Success {
            return invalid(
                "recommendation",
                "is required for a successful optimization",
            );
        }

        Ok(())
    }

    /// Validate the response and prove that every ranked candidate reports
    /// exactly the objective dimensions requested by the caller.
    pub fn validate_against(
        &self,
        request: &OptimizeRequest,
    ) -> Result<(), OptimizationContractError> {
        request.validate()?;
        self.validate()?;
        let requested: BTreeSet<&str> = request
            .objective
            .dimensions
            .iter()
            .map(|dimension| dimension.id.as_str())
            .collect();
        for candidate in &self.candidates {
            let reported: BTreeSet<&str> = candidate
                .scores
                .iter()
                .map(|score| score.objective_id.as_str())
                .collect();
            if reported != requested {
                return invalid(
                    "candidates[].scores",
                    "must report every requested objective dimension exactly once",
                );
            }
        }
        Ok(())
    }
}

fn validate_artifact(artifact: &OptimizationArtifact) -> Result<(), OptimizationContractError> {
    validate_identifier("artifact.id", &artifact.id)?;
    validate_identifier("artifact.kind", &artifact.kind)?;
    if artifact.content.is_null() {
        return invalid("artifact.content", "must not be null");
    }
    if let Some(media_type) = &artifact.media_type {
        validate_text("artifact.mediaType", media_type)?;
    }
    if let Some(source) = &artifact.source {
        validate_text("artifact.source", source)?;
    }
    Ok(())
}

fn validate_constraints(
    constraints: &OptimizationConstraints,
) -> Result<(), OptimizationContractError> {
    if !(1..=1_000).contains(&constraints.max_iterations) {
        return invalid("constraints.maxIterations", "must be in 1..=1000");
    }
    if !(1..=1_000).contains(&constraints.population_size) {
        return invalid("constraints.populationSize", "must be in 1..=1000");
    }
    if !(1..=10_000).contains(&constraints.max_candidates) {
        return invalid("constraints.maxCandidates", "must be in 1..=10000");
    }
    if constraints.max_candidates < constraints.population_size {
        return invalid(
            "constraints.maxCandidates",
            "must be greater than or equal to populationSize",
        );
    }
    if !(1_000..=600_000).contains(&constraints.timeout_ms) {
        return invalid("constraints.timeoutMs", "must be in 1000..=600000");
    }
    if constraints.max_cost_microunits == Some(0) {
        return invalid(
            "constraints.maxCostMicrounits",
            "must be positive when supplied",
        );
    }
    let mut mutation_operators = BTreeSet::new();
    for operator in &constraints.mutation_operators {
        validate_identifier("constraints.mutationOperators[]", operator)?;
        if !mutation_operators.insert(operator.as_str()) {
            return invalid("constraints.mutationOperators[]", "must be unique");
        }
    }
    Ok(())
}

fn validate_identifier(field: &'static str, value: &str) -> Result<(), OptimizationContractError> {
    validate_text(field, value)?;
    if !value
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphanumeric)
        || !value.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-' | b':' | b'/')
        })
    {
        return invalid(field, "must be an identifier");
    }
    Ok(())
}

fn validate_text(field: &'static str, value: &str) -> Result<(), OptimizationContractError> {
    if value.trim().is_empty() {
        return invalid(field, "must not be empty");
    }
    if value.len() > 16_384 || value.chars().any(char::is_control) {
        return invalid(field, "must be bounded text without control characters");
    }
    Ok(())
}

fn is_sha256_digest(value: &str) -> bool {
    value
        .strip_prefix("sha256:")
        .is_some_and(|hex| hex.len() == 64 && hex.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

fn invalid<T>(
    field: &'static str,
    reason: impl Into<String>,
) -> Result<T, OptimizationContractError> {
    Err(OptimizationContractError::InvalidField {
        field,
        reason: reason.into(),
    })
}

const fn default_max_iterations() -> u32 {
    10
}

const fn default_population_size() -> u32 {
    5
}

const fn default_max_candidates() -> u32 {
    50
}

const fn default_timeout_ms() -> u64 {
    60_000
}

const fn default_true() -> bool {
    true
}

const fn default_weight() -> f64 {
    1.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn artifact(id: &str) -> OptimizationArtifact {
        OptimizationArtifact {
            id: id.into(),
            kind: "prompt".into(),
            content: json!("Summarize the task."),
            media_type: Some("text/plain".into()),
            source: Some("inline".into()),
            provenance: json!({}),
        }
    }

    fn request() -> OptimizeRequest {
        OptimizeRequest {
            schema: OPTIMIZE_REQUEST_SCHEMA.into(),
            artifact: artifact("seed"),
            objective: OptimizationObjective {
                description: "Improve correctness without increasing latency.".into(),
                dimensions: vec![
                    ObjectiveDimension {
                        id: "quality".into(),
                        description: "Held-out task quality".into(),
                        direction: OptimizationDirection::Maximize,
                        weight: 1.0,
                    },
                    ObjectiveDimension {
                        id: "latency".into(),
                        description: "Evaluation latency".into(),
                        direction: OptimizationDirection::Minimize,
                        weight: 0.2,
                    },
                ],
            },
            evaluator: OptimizationEvaluator {
                id: "company.eval".into(),
                version: "1".into(),
                kind: "dspy_metric".into(),
                metrics: vec![
                    EvaluatorMetric {
                        objective_id: "quality".into(),
                        adapter: "held_out_eval".into(),
                        config: json!({}),
                    },
                    EvaluatorMetric {
                        objective_id: "latency".into(),
                        adapter: "wall_clock".into(),
                        config: json!({}),
                    },
                ],
                config: json!({}),
            },
            constraints: OptimizationConstraints::default(),
            metadata: json!({}),
        }
    }

    fn response() -> OptimizeResponse {
        let candidate = OptimizationCandidate {
            id: "candidate-1".into(),
            rank: 1,
            artifact: artifact("candidate-artifact-1"),
            scores: vec![
                OptimizationScore {
                    objective_id: "quality".into(),
                    value: 0.91,
                    evidence: json!({"evalSet": "held-out-1"}),
                },
                OptimizationScore {
                    objective_id: "latency".into(),
                    value: 120.0,
                    evidence: json!({"unit": "milliseconds"}),
                },
            ],
            aggregate_score: Some(0.91),
            constraints_satisfied: true,
            feedback: vec!["More explicit output constraints.".into()],
        };
        OptimizeResponse {
            schema: OPTIMIZE_RESPONSE_SCHEMA.into(),
            optimizer: OptimizerIdentity {
                id: "gepa".into(),
                version: "1".into(),
                strategy: "reflective_pareto".into(),
            },
            candidates: vec![candidate],
            pareto_front: vec!["candidate-1".into()],
            lineage: vec![OptimizationLineageNode {
                candidate_id: "candidate-1".into(),
                generation: 0,
                parent_ids: vec![],
                operation: "seed".into(),
                actionable_side_information: json!({}),
            }],
            receipts: vec![OptimizationReceipt {
                schema: OPTIMIZATION_RECEIPT_SCHEMA.into(),
                id: "receipt-1".into(),
                kind: "evaluation".into(),
                status: OptimizationReceiptStatus::Verified,
                candidate_id: Some("candidate-1".into()),
                request_digest: None,
                output_digest: None,
                evidence: json!({}),
            }],
            recommendation: Some(OptimizationRecommendation {
                decision: OptimizationRecommendationDecision::Propose,
                candidate_id: Some("candidate-1".into()),
                rationale: "Highest quality while satisfying constraints.".into(),
            }),
            terminal_outcome: OptimizationTerminalOutcome::Success,
        }
    }

    #[test]
    fn request_round_trips_and_validates() {
        let request = request();
        request.validate().unwrap();
        let encoded = serde_json::to_value(&request).unwrap();
        assert_eq!(encoded["constraints"]["maxIterations"], 10);
        assert_eq!(encoded["evaluator"]["metrics"][0]["objectiveId"], "quality");
        let decoded: OptimizeRequest = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded, request);
    }

    #[test]
    fn request_rejects_unmapped_objective() {
        let mut request = request();
        request.evaluator.metrics.pop();
        assert!(request.validate().is_err());
    }

    #[test]
    fn response_validates_rank_lineage_pareto_and_receipts() {
        response().validate_against(&request()).unwrap();
    }

    #[test]
    fn response_rejects_unknown_pareto_candidate() {
        let mut response = response();
        response.pareto_front = vec!["missing".into()];
        assert!(matches!(
            response.validate(),
            Err(OptimizationContractError::InvalidReference {
                field: "paretoFront[]",
                ..
            })
        ));
    }

    #[test]
    fn response_rejects_missing_requested_objective_score() {
        let mut response = response();
        response.candidates[0]
            .scores
            .retain(|score| score.objective_id == "quality");
        assert!(response.validate_against(&request()).is_err());
    }
}
