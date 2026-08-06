//! Canonical, deterministic contract for workflow-economics evidence.
//!
//! This module deliberately contains no LLM-authored arithmetic. Models may collect
//! assumptions and explain a calculator receipt, but authoritative numbers must be
//! produced from a validated [`WorkflowEconomicsContract`] by a versioned calculator.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

pub mod backfill;
pub mod calculator;
pub mod evidence;
pub mod human_effort;
pub mod pilot_metrics;
pub mod sensitivity;
pub mod value_procurement;

pub const CONTRACT_VERSION: &str = "workflow-economics.contract.v1";
pub const FORMULA_VERSION: &str = "workflow-economics.formulas.v1";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowEconomicsContract {
    pub contract_version: String,
    pub formula_version: String,
    pub identity: WorkflowIdentity,
    pub observation: ObservationWindow,
    pub reporting_currency: String,
    pub inputs: Vec<EconomicInput>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowIdentity {
    pub company_id: Uuid,
    /// Stable product-owned key, independent of display copy.
    pub workflow_key: String,
    /// Immutable definition revision used during the observation window.
    pub workflow_version: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObservationWindow {
    pub starts_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
    /// The latest event time included by the snapshot query.
    pub as_of: DateTime<Utc>,
    pub cohort: CohortDefinition,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CohortDefinition {
    AllEligibleRuns,
    CompletedRuns,
    Named { key: String, revision: String },
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Metric {
    WorkflowVolume,
    CustomerValuePerWorkflow,
    VariableCostPerWorkflow,
    FixedCostPerWindow,
    ActiveHumanReviewSecondsPerWorkflow,
    LoadedHumanLaborCostPerHour,
    ApprovalQueueLatencySecondsPerWorkflow,
    ProcurementEventCount,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EconomicInput {
    pub metric: Metric,
    pub value: EvidenceValue,
    pub unit: Unit,
    pub source: EvidenceSource,
    pub as_of: DateTime<Utc>,
    pub confidence: Confidence,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum EvidenceValue {
    Known {
        /// Exact canonical base-10 value. Exponents, commas, `+`, and insignificant
        /// leading or trailing zeroes are forbidden.
        decimal: String,
    },
    Unknown {
        reason: UnknownReason,
        detail: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnknownReason {
    NotObserved,
    NotSettled,
    NotAllocated,
    Withheld,
    NotApplicable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Unit {
    Money { currency: String },
    Count { entity: String },
    Seconds,
    Ratio,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvidenceSource {
    pub provenance: ProvenanceClass,
    pub source_type: String,
    pub source_id: String,
    /// Required for derived values and forbidden for non-derived values.
    pub derivation: Option<DerivationRef>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProvenanceClass {
    Observed,
    OperatorSupplied,
    Estimated,
    Derived,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DerivationRef {
    pub formula_version: String,
    pub input_source_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Confidence {
    Verified,
    High,
    Medium,
    Low,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompletenessGrade {
    CompleteObserved,
    CompleteWithAssumptions,
    Partial,
    Insufficient,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContractAssessment {
    pub completeness: CompletenessGrade,
    pub missing_or_unknown: Vec<Metric>,
    pub assumption_metrics: Vec<Metric>,
    pub input_digest: String,
    pub calculation_authority: CalculationAuthority,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CalculationAuthority {
    DeterministicEngine,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutputMetric {
    RevenueOrValue,
    BaseVariableCostPerWorkflow,
    ActiveHumanCostPerWorkflow,
    ActiveHumanCostTotal,
    FullyLoadedVariableCostPerWorkflow,
    VariableCostTotal,
    FixedCostTotal,
    TotalCost,
    CostPerAttemptedWorkflow,
    CostPerTerminalWorkflow,
    CostPerSuccessfulWorkflow,
    CustomerValuePerSuccessfulWorkflow,
    ContributionPerWorkflow,
    ContributionTotal,
    OperatingSurplus,
    GrossMarginRatio,
    BreakEvenPrice,
    BreakEvenVolume,
    PaybackSeconds,
}

/// One receipt-backed calculator result. Reusing [`EvidenceValue`] makes a
/// refused/undefined output explicitly unknown instead of coercing it to zero.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EconomicOutput {
    pub metric: OutputMetric,
    pub value: EvidenceValue,
    pub unit: Unit,
    pub as_of: DateTime<Utc>,
    pub confidence: Confidence,
    pub derivation: OutputDerivation,
    pub explanation: String,
    pub rounding_policy: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutputDerivation {
    pub formula_version: String,
    pub input_digest: String,
    pub input_source_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CalculationReceipt {
    pub receipt_version: String,
    pub company_id: Uuid,
    pub workflow_key: String,
    pub workflow_version: String,
    pub scenario_key: String,
    pub formula_version: String,
    pub input_digest: String,
    pub evidence_snapshot_digest: String,
    pub output_digest: String,
    pub reporting_currency: String,
    pub observation_as_of: DateTime<Utc>,
    pub calculated_at: DateTime<Utc>,
    pub calculation_authority: CalculationAuthority,
    pub outputs: Vec<EconomicOutput>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "code", rename_all = "snake_case")]
pub enum ContractRefusal {
    UnsupportedContractVersion { supplied: String },
    UnsupportedFormulaVersion { supplied: String },
    InvalidWorkflowIdentity { field: String },
    InvalidObservationWindow { detail: String },
    InvalidCurrency { supplied: String },
    MixedCurrency { expected: String, found: String },
    InvalidUnit { metric: Metric, detail: String },
    InvalidDecimal { metric: Metric, supplied: String },
    DuplicateMetric { metric: Metric },
    EvidenceAfterAsOf { metric: Metric },
    InvalidSource { metric: Metric, detail: String },
    InsufficientEvidence { missing: Vec<Metric> },
}

impl WorkflowEconomicsContract {
    pub fn validate(&self) -> Result<ContractAssessment, ContractRefusal> {
        if self.contract_version != CONTRACT_VERSION {
            return Err(ContractRefusal::UnsupportedContractVersion {
                supplied: self.contract_version.clone(),
            });
        }
        if self.formula_version != FORMULA_VERSION {
            return Err(ContractRefusal::UnsupportedFormulaVersion {
                supplied: self.formula_version.clone(),
            });
        }
        validate_identity(&self.identity)?;
        validate_window(&self.observation)?;
        validate_currency(&self.reporting_currency)?;

        let mut seen = BTreeSet::new();
        for input in &self.inputs {
            if !seen.insert(input.metric.clone()) {
                return Err(ContractRefusal::DuplicateMetric {
                    metric: input.metric.clone(),
                });
            }
            if input.as_of > self.observation.as_of {
                return Err(ContractRefusal::EvidenceAfterAsOf {
                    metric: input.metric.clone(),
                });
            }
            validate_unit(input, &self.reporting_currency)?;
            validate_source(input)?;
            if let EvidenceValue::Known { decimal } = &input.value {
                if !is_canonical_decimal(decimal) {
                    return Err(ContractRefusal::InvalidDecimal {
                        metric: input.metric.clone(),
                        supplied: decimal.clone(),
                    });
                }
            }
        }

        let required = required_metrics();
        let by_metric: BTreeMap<_, _> = self
            .inputs
            .iter()
            .map(|input| (input.metric.clone(), input))
            .collect();
        let missing_or_unknown: Vec<_> = required
            .iter()
            .filter(|metric| {
                by_metric
                    .get(metric)
                    .map(|input| matches!(input.value, EvidenceValue::Unknown { .. }))
                    .unwrap_or(true)
            })
            .cloned()
            .collect();
        let assumption_metrics: Vec<_> = required
            .iter()
            .filter(|metric| {
                by_metric.get(metric).is_some_and(|input| {
                    matches!(
                        input.source.provenance,
                        ProvenanceClass::OperatorSupplied | ProvenanceClass::Estimated
                    )
                })
            })
            .cloned()
            .collect();

        let completeness = if missing_or_unknown.is_empty() && assumption_metrics.is_empty() {
            CompletenessGrade::CompleteObserved
        } else if missing_or_unknown.is_empty() {
            CompletenessGrade::CompleteWithAssumptions
        } else if missing_or_unknown.len() < required.len() {
            CompletenessGrade::Partial
        } else {
            CompletenessGrade::Insufficient
        };

        Ok(ContractAssessment {
            completeness,
            missing_or_unknown,
            assumption_metrics,
            input_digest: self.canonical_digest(),
            calculation_authority: CalculationAuthority::DeterministicEngine,
        })
    }

    /// Refuses calculator execution until all formula-required evidence is known.
    pub fn require_calculable(&self) -> Result<ContractAssessment, ContractRefusal> {
        let assessment = self.validate()?;
        if assessment.missing_or_unknown.is_empty() {
            Ok(assessment)
        } else {
            Err(ContractRefusal::InsufficientEvidence {
                missing: assessment.missing_or_unknown,
            })
        }
    }

    /// Stable SHA-256 over canonical JSON with inputs sorted by metric.
    pub fn canonical_digest(&self) -> String {
        let mut canonical = self.clone();
        canonical
            .inputs
            .sort_by(|left, right| left.metric.cmp(&right.metric));
        let bytes = serde_json::to_vec(&canonical)
            .expect("WorkflowEconomicsContract contains only serializable values");
        format!("sha256:{:x}", Sha256::digest(bytes))
    }
}

fn required_metrics() -> BTreeSet<Metric> {
    [
        Metric::WorkflowVolume,
        Metric::CustomerValuePerWorkflow,
        Metric::VariableCostPerWorkflow,
        Metric::FixedCostPerWindow,
        Metric::ActiveHumanReviewSecondsPerWorkflow,
        Metric::LoadedHumanLaborCostPerHour,
    ]
    .into_iter()
    .collect()
}

fn validate_identity(identity: &WorkflowIdentity) -> Result<(), ContractRefusal> {
    if identity.company_id.is_nil() {
        return Err(ContractRefusal::InvalidWorkflowIdentity {
            field: "company_id".into(),
        });
    }
    for (field, value) in [
        ("workflow_key", identity.workflow_key.as_str()),
        ("workflow_version", identity.workflow_version.as_str()),
    ] {
        if value.trim().is_empty() || value.trim() != value {
            return Err(ContractRefusal::InvalidWorkflowIdentity {
                field: field.into(),
            });
        }
    }
    Ok(())
}

fn validate_window(window: &ObservationWindow) -> Result<(), ContractRefusal> {
    if window.ends_at <= window.starts_at {
        return Err(ContractRefusal::InvalidObservationWindow {
            detail: "ends_at must be later than starts_at".into(),
        });
    }
    if window.as_of < window.ends_at {
        return Err(ContractRefusal::InvalidObservationWindow {
            detail: "as_of must be at or later than ends_at".into(),
        });
    }
    if let CohortDefinition::Named { key, revision } = &window.cohort {
        if key.trim().is_empty() || revision.trim().is_empty() {
            return Err(ContractRefusal::InvalidObservationWindow {
                detail: "named cohort requires non-empty key and revision".into(),
            });
        }
    }
    Ok(())
}

fn validate_currency(currency: &str) -> Result<(), ContractRefusal> {
    if currency.len() != 3 || !currency.bytes().all(|byte| byte.is_ascii_uppercase()) {
        return Err(ContractRefusal::InvalidCurrency {
            supplied: currency.into(),
        });
    }
    Ok(())
}

fn validate_unit(input: &EconomicInput, reporting_currency: &str) -> Result<(), ContractRefusal> {
    let valid = match (&input.metric, &input.unit) {
        (Metric::WorkflowVolume, Unit::Count { entity }) => entity == "workflow",
        (Metric::ProcurementEventCount, Unit::Count { entity }) => entity == "procurement_event",
        (
            Metric::CustomerValuePerWorkflow
            | Metric::VariableCostPerWorkflow
            | Metric::FixedCostPerWindow
            | Metric::LoadedHumanLaborCostPerHour,
            Unit::Money { currency },
        ) => {
            validate_currency(currency)?;
            if currency != reporting_currency {
                return Err(ContractRefusal::MixedCurrency {
                    expected: reporting_currency.into(),
                    found: currency.clone(),
                });
            }
            true
        }
        (
            Metric::ActiveHumanReviewSecondsPerWorkflow
            | Metric::ApprovalQueueLatencySecondsPerWorkflow,
            Unit::Seconds,
        ) => true,
        _ => false,
    };
    if valid {
        Ok(())
    } else {
        Err(ContractRefusal::InvalidUnit {
            metric: input.metric.clone(),
            detail: "unit does not match the metric contract".into(),
        })
    }
}

fn validate_source(input: &EconomicInput) -> Result<(), ContractRefusal> {
    if input.source.source_type.trim().is_empty() || input.source.source_id.trim().is_empty() {
        return Err(ContractRefusal::InvalidSource {
            metric: input.metric.clone(),
            detail: "source_type and source_id are required".into(),
        });
    }
    // Mirrors the value/procurement ledgers: an LLM-scored source can never
    // ground an economics input, regardless of claimed provenance.
    if input
        .source
        .source_type
        .trim()
        .to_ascii_lowercase()
        .starts_with("llm")
    {
        return Err(ContractRefusal::InvalidSource {
            metric: input.metric.clone(),
            detail: "llm-scored sources cannot ground economics evidence".into(),
        });
    }
    match (&input.source.provenance, &input.source.derivation) {
        (ProvenanceClass::Derived, Some(derivation))
            if !derivation.formula_version.trim().is_empty()
                && !derivation.input_source_ids.is_empty()
                && derivation
                    .input_source_ids
                    .iter()
                    .all(|source_id| !source_id.trim().is_empty()) =>
        {
            Ok(())
        }
        (ProvenanceClass::Derived, _) => Err(ContractRefusal::InvalidSource {
            metric: input.metric.clone(),
            detail: "derived evidence requires a formula version and input source ids".into(),
        }),
        (_, None) => Ok(()),
        (_, Some(_)) => Err(ContractRefusal::InvalidSource {
            metric: input.metric.clone(),
            detail: "only derived evidence may carry a derivation".into(),
        }),
    }
}

fn is_canonical_decimal(value: &str) -> bool {
    if value.is_empty() || value.starts_with('+') || value.contains(['e', 'E', ',']) {
        return false;
    }
    let unsigned = value.strip_prefix('-').unwrap_or(value);
    if unsigned.is_empty() {
        return false;
    }
    let mut parts = unsigned.split('.');
    let integer = parts.next().unwrap_or_default();
    let fraction = parts.next();
    if parts.next().is_some()
        || integer.is_empty()
        || !integer.bytes().all(|byte| byte.is_ascii_digit())
        || (integer.len() > 1 && integer.starts_with('0'))
    {
        return false;
    }
    if let Some(fraction) = fraction {
        if fraction.is_empty()
            || !fraction.bytes().all(|byte| byte.is_ascii_digit())
            || fraction.ends_with('0')
        {
            return false;
        }
    }
    if value.starts_with('-')
        && unsigned
            .chars()
            .all(|character| character == '0' || character == '.')
    {
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn timestamp(day: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 7, day, 0, 0, 0).unwrap()
    }

    fn input(
        metric: Metric,
        value: &str,
        unit: Unit,
        provenance: ProvenanceClass,
    ) -> EconomicInput {
        EconomicInput {
            metric,
            value: EvidenceValue::Known {
                decimal: value.into(),
            },
            unit,
            source: EvidenceSource {
                provenance,
                source_type: "test_receipt".into(),
                source_id: Uuid::new_v4().to_string(),
                derivation: None,
            },
            as_of: timestamp(28),
            confidence: Confidence::Verified,
        }
    }

    fn contract() -> WorkflowEconomicsContract {
        let money = || Unit::Money {
            currency: "USD".into(),
        };
        WorkflowEconomicsContract {
            contract_version: CONTRACT_VERSION.into(),
            formula_version: FORMULA_VERSION.into(),
            identity: WorkflowIdentity {
                company_id: Uuid::new_v4(),
                workflow_key: "invoice_reconciliation".into(),
                workflow_version: "v3".into(),
            },
            observation: ObservationWindow {
                starts_at: timestamp(1),
                ends_at: timestamp(28),
                as_of: timestamp(29),
                cohort: CohortDefinition::CompletedRuns,
            },
            reporting_currency: "USD".into(),
            inputs: vec![
                input(
                    Metric::WorkflowVolume,
                    "1000",
                    Unit::Count {
                        entity: "workflow".into(),
                    },
                    ProvenanceClass::Observed,
                ),
                input(
                    Metric::CustomerValuePerWorkflow,
                    "4.5",
                    money(),
                    ProvenanceClass::Observed,
                ),
                input(
                    Metric::VariableCostPerWorkflow,
                    "1.25",
                    money(),
                    ProvenanceClass::Observed,
                ),
                input(
                    Metric::FixedCostPerWindow,
                    "800",
                    money(),
                    ProvenanceClass::Observed,
                ),
                input(
                    Metric::ActiveHumanReviewSecondsPerWorkflow,
                    "30",
                    Unit::Seconds,
                    ProvenanceClass::Observed,
                ),
                input(
                    Metric::LoadedHumanLaborCostPerHour,
                    "36",
                    money(),
                    ProvenanceClass::Observed,
                ),
                input(
                    Metric::ApprovalQueueLatencySecondsPerWorkflow,
                    "7200",
                    Unit::Seconds,
                    ProvenanceClass::Observed,
                ),
            ],
        }
    }

    #[test]
    fn accepts_complete_tenant_scoped_contract_with_stable_identity() {
        let assessment = contract().require_calculable().unwrap();
        assert_eq!(assessment.completeness, CompletenessGrade::CompleteObserved);
        assert_eq!(
            assessment.calculation_authority,
            CalculationAuthority::DeterministicEngine
        );
    }

    #[test]
    fn enforces_window_and_as_of_semantics() {
        let mut invalid = contract();
        invalid.observation.as_of = timestamp(27);
        assert!(matches!(
            invalid.validate(),
            Err(ContractRefusal::InvalidObservationWindow { .. })
        ));

        let mut future_evidence = contract();
        future_evidence.inputs[0].as_of = Utc.with_ymd_and_hms(2026, 7, 30, 0, 0, 0).unwrap();
        assert!(matches!(
            future_evidence.validate(),
            Err(ContractRefusal::EvidenceAfterAsOf { .. })
        ));
    }

    #[test]
    fn refuses_mixed_currency_and_noncanonical_decimals() {
        let mut mixed = contract();
        mixed.inputs[1].unit = Unit::Money {
            currency: "EUR".into(),
        };
        assert!(matches!(
            mixed.validate(),
            Err(ContractRefusal::MixedCurrency { .. })
        ));

        for invalid_decimal in ["01", "1.0", "1e3", "+1", "-0"] {
            let mut invalid = contract();
            invalid.inputs[0].value = EvidenceValue::Known {
                decimal: invalid_decimal.into(),
            };
            assert!(matches!(
                invalid.validate(),
                Err(ContractRefusal::InvalidDecimal { .. })
            ));
        }
    }

    #[test]
    fn missing_evidence_is_unknown_and_never_zero() {
        let mut incomplete = contract();
        incomplete.inputs[2].value = EvidenceValue::Unknown {
            reason: UnknownReason::NotSettled,
            detail: "two provider receipts remain unsettled".into(),
        };
        let assessment = incomplete.validate().unwrap();
        assert_eq!(assessment.completeness, CompletenessGrade::Partial);
        assert_eq!(
            assessment.missing_or_unknown,
            vec![Metric::VariableCostPerWorkflow]
        );
        assert!(matches!(
            incomplete.require_calculable(),
            Err(ContractRefusal::InsufficientEvidence { .. })
        ));
    }

    #[test]
    fn grades_operator_and_estimated_inputs_as_assumptions() {
        let mut assumed = contract();
        assumed.inputs[1].source.provenance = ProvenanceClass::OperatorSupplied;
        assumed.inputs[1].confidence = Confidence::Low;
        let assessment = assumed.validate().unwrap();
        assert_eq!(
            assessment.completeness,
            CompletenessGrade::CompleteWithAssumptions
        );
        assert_eq!(
            assessment.assumption_metrics,
            vec![Metric::CustomerValuePerWorkflow]
        );
    }

    #[test]
    fn active_review_effort_and_queue_latency_are_not_interchangeable() {
        let mut invalid = contract();
        let queue = invalid
            .inputs
            .iter_mut()
            .find(|input| input.metric == Metric::ApprovalQueueLatencySecondsPerWorkflow)
            .unwrap();
        queue.unit = Unit::Count {
            entity: "workflow".into(),
        };
        assert!(matches!(
            invalid.validate(),
            Err(ContractRefusal::InvalidUnit {
                metric: Metric::ApprovalQueueLatencySecondsPerWorkflow,
                ..
            })
        ));
        assert_ne!(
            Metric::ActiveHumanReviewSecondsPerWorkflow,
            Metric::ApprovalQueueLatencySecondsPerWorkflow
        );
    }

    #[test]
    fn digest_is_deterministic_across_input_order() {
        let first = contract();
        let mut reordered = first.clone();
        reordered.inputs.reverse();
        assert_eq!(first.canonical_digest(), reordered.canonical_digest());
    }

    #[test]
    fn derived_evidence_requires_a_formula_and_source_lineage() {
        let mut derived = contract();
        derived.inputs[1].source.provenance = ProvenanceClass::Derived;
        assert!(matches!(
            derived.validate(),
            Err(ContractRefusal::InvalidSource { .. })
        ));
        derived.inputs[1].source.derivation = Some(DerivationRef {
            formula_version: FORMULA_VERSION.into(),
            input_source_ids: vec!["contract:paid-001".into()],
        });
        assert!(derived.validate().is_ok());
    }

    #[test]
    fn output_receipt_carries_units_lineage_confidence_and_null_semantics() {
        let contract = contract();
        let digest = contract.canonical_digest();
        let receipt = CalculationReceipt {
            receipt_version: "workflow-economics.receipt.v1".into(),
            company_id: contract.identity.company_id,
            workflow_key: contract.identity.workflow_key,
            workflow_version: contract.identity.workflow_version,
            scenario_key: "baseline".into(),
            formula_version: FORMULA_VERSION.into(),
            input_digest: digest.clone(),
            evidence_snapshot_digest: "sha256:snapshot".into(),
            output_digest: "sha256:output".into(),
            reporting_currency: "USD".into(),
            observation_as_of: contract.observation.as_of,
            calculated_at: timestamp(29),
            calculation_authority: CalculationAuthority::DeterministicEngine,
            outputs: vec![EconomicOutput {
                metric: OutputMetric::GrossMarginRatio,
                value: EvidenceValue::Unknown {
                    reason: UnknownReason::NotApplicable,
                    detail: "zero_denominator".into(),
                },
                unit: Unit::Ratio,
                as_of: timestamp(29),
                confidence: Confidence::Verified,
                derivation: OutputDerivation {
                    formula_version: FORMULA_VERSION.into(),
                    input_digest: digest,
                    input_source_ids: vec!["test_receipt:volume".into()],
                },
                explanation: "gross_margin_ratio = operating_surplus / revenue_or_value".into(),
                rounding_policy: "half_even_at_currency_scale".into(),
            }],
        };
        let encoded = serde_json::to_string(&receipt).unwrap();
        let decoded: CalculationReceipt = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, receipt);
        assert!(matches!(
            decoded.outputs[0].value,
            EvidenceValue::Unknown { .. }
        ));
    }
}
