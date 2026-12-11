//! Bounded deterministic scenario bands and failure-threshold detection.
//!
//! Axis points carry explicit typed overrides. A label such as "retry rate"
//! never implies a hidden cost formula: the caller must provide the exact
//! contract overrides and their lineage for every point.

use super::calculator::fixed_decimal::FixedDecimal;
use super::calculator::{calculate, CalculatorRefusal, CalculatorRequest};
use super::{
    CalculationReceipt, CompletenessGrade, Confidence, EvidenceValue, Metric, OutputMetric,
    ProvenanceClass, Unit, WorkflowEconomicsContract,
};
use crate::company_os::workflow_economics::evidence::WorkflowEvidenceSnapshot;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

pub const SENSITIVITY_VERSION: &str = "workflow-economics.sensitivity.v1";
pub const MAX_AXIS_POINTS: usize = 21;
pub const MAX_GRID_CELLS: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SensitivityDimension {
    WorkflowVolume,
    ExceptionRate,
    RetryRate,
    HumanReviewRate,
    HumanReviewSeconds,
    LoadedLaborRate,
    ModelToolCost,
    FixedCost,
    Price,
    CustomerValue,
    ProcurementDelay,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScenarioBand {
    Low,
    Base,
    High,
    Custom,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MetricOverride {
    pub metric: Metric,
    pub decimal: String,
    pub source_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SensitivityPoint {
    pub point_key: String,
    pub band: ScenarioBand,
    pub axis_value: String,
    pub unit: Unit,
    pub overrides: Vec<MetricOverride>,
    pub procurement_delay_seconds: Option<u64>,
    /// Marks a discrete tier, policy, or capacity boundary from the prior point.
    pub discontinuous_from_previous: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SensitivityAxis {
    pub axis_key: String,
    pub dimension: SensitivityDimension,
    pub points: Vec<SensitivityPoint>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompletenessRequirement {
    AllowAssumptions,
    CompleteObserved,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FailurePolicy {
    pub minimum_margin_ratio: Option<String>,
    pub maximum_payback_seconds: Option<u64>,
    pub maximum_active_review_seconds_per_window: Option<String>,
    pub completeness: CompletenessRequirement,
    pub maximum_procurement_delay_seconds: Option<u64>,
}

#[derive(Debug)]
pub struct SensitivityRequest<'a> {
    pub contract: &'a WorkflowEconomicsContract,
    pub evidence_snapshot: &'a WorkflowEvidenceSnapshot,
    pub scenario_key: &'a str,
    pub axes: Vec<SensitivityAxis>,
    pub failure_policy: FailurePolicy,
    pub currency_scale: u32,
    pub max_cells: usize,
    /// Deterministic cancellation boundary used by callers that have observed a
    /// cancellation request. `Some(n)` evaluates exactly the first `n` cells.
    pub cancel_after_cells: Option<usize>,
    pub calculated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "code", rename_all = "snake_case")]
pub enum SensitivityRefusal {
    InvalidScenarioKey,
    AxisCount {
        supplied: usize,
    },
    EmptyAxis {
        axis_key: String,
    },
    TooManyPoints {
        axis_key: String,
        supplied: usize,
    },
    DuplicateAxisKey {
        axis_key: String,
    },
    DuplicatePointKey {
        axis_key: String,
        point_key: String,
    },
    InvalidAxisValue {
        axis_key: String,
        point_key: String,
    },
    InvalidOverride {
        axis_key: String,
        point_key: String,
        detail: String,
    },
    OverlappingOverrides {
        metric: Metric,
    },
    MissingProcurementDelay {
        axis_key: String,
        point_key: String,
    },
    ResourceLimit {
        requested: usize,
        allowed: usize,
    },
    InvalidFailurePolicy {
        field: String,
    },
    Calculator {
        refusal: CalculatorRefusal,
    },
}

impl From<CalculatorRefusal> for SensitivityRefusal {
    fn from(refusal: CalculatorRefusal) -> Self {
        Self::Calculator { refusal }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureKind {
    ContributionNonPositive,
    MarginBelowTarget,
    PaybackBeyondTarget,
    ReviewCapacityExceeded,
    EvidenceCompletenessBelowPolicy,
    ProcurementDelayBeyondLimit,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScenarioCoordinate {
    pub axis_key: String,
    pub dimension: SensitivityDimension,
    pub point_key: String,
    pub band: ScenarioBand,
    pub axis_value: String,
    pub unit: Unit,
    pub overrides: Vec<MetricOverride>,
    pub procurement_delay_seconds: Option<u64>,
    pub discontinuous_from_previous: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SensitivityCell {
    pub coordinates: Vec<ScenarioCoordinate>,
    pub assumptions_digest: String,
    pub calculator_input_digest: String,
    pub calculator_output_digest: String,
    pub completeness: CompletenessGrade,
    pub failures: Vec<FailureKind>,
    pub receipt: CalculationReceipt,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThresholdStatus {
    Crossed {
        left_value: String,
        left_failed: bool,
        right_value: String,
        right_failed: bool,
    },
    Discontinuous {
        left_value: String,
        right_value: String,
    },
    NonMonotonic,
    AlwaysFail,
    NeverFail,
    Incomplete,
    NotApplicableTwoWay,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FailureThreshold {
    pub axis_key: String,
    pub dimension: SensitivityDimension,
    pub failure: FailureKind,
    pub status: ThresholdStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SensitivityTermination {
    Completed,
    Cancelled {
        evaluated_cells: usize,
        total_cells: usize,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SensitivityReport {
    pub sensitivity_version: String,
    pub scenario_key: String,
    pub band_semantics: String,
    pub axes: Vec<SensitivityAxis>,
    pub failure_policy: FailurePolicy,
    pub cells: Vec<SensitivityCell>,
    pub thresholds: Vec<FailureThreshold>,
    pub termination: SensitivityTermination,
    pub input_digest: String,
    pub output_digest: String,
}

pub fn evaluate_sensitivity(
    request: &SensitivityRequest<'_>,
) -> Result<SensitivityReport, SensitivityRefusal> {
    let mut axes = validate_request(request)?;
    axes.sort_by(|left, right| left.axis_key.cmp(&right.axis_key));
    let total_cells = axes.iter().map(|axis| axis.points.len()).product();
    let evaluation_limit = request
        .cancel_after_cells
        .unwrap_or(total_cells)
        .min(total_cells);
    // Eager base-contract check: fails a malformed contract even when
    // `cancel_after_cells` caps evaluation at zero cells, before any
    // per-cell overrides below are ever applied.
    request
        .contract
        .validate()
        .map_err(CalculatorRefusal::from)?;
    let combinations = combinations(&axes);
    let mut cells = Vec::with_capacity(evaluation_limit);
    for coordinates in combinations.into_iter().take(evaluation_limit) {
        let mut contract = request.contract.clone();
        apply_coordinates(&mut contract, &coordinates)?;
        // Completeness must reflect this cell's own overrides: apply_coordinates
        // can turn a previously-Unknown or previously-Observed input into an
        // OperatorSupplied one, which changes what validate() derives. Reusing
        // one assessment computed from the un-overridden base contract made
        // every cell's completeness — and its EvidenceCompletenessBelowPolicy
        // failure — identical regardless of what each axis point assumed.
        let cell_assessment = contract
            .validate()
            .map_err(CalculatorRefusal::from)?;
        let receipt = calculate(&CalculatorRequest {
            contract: &contract,
            evidence_snapshot: request.evidence_snapshot,
            scenario_key: &cell_scenario_key(request.scenario_key, &coordinates),
            calculated_at: request.calculated_at,
            currency_scale: request.currency_scale,
        })?;
        let failures = evaluate_failures(
            &contract,
            &receipt,
            &coordinates,
            &cell_assessment.completeness,
            &request.failure_policy,
        )?;
        let assumptions_digest = digest(&(SENSITIVITY_VERSION, &coordinates));
        cells.push(SensitivityCell {
            coordinates,
            assumptions_digest,
            calculator_input_digest: receipt.input_digest.clone(),
            calculator_output_digest: receipt.output_digest.clone(),
            completeness: cell_assessment.completeness.clone(),
            failures,
            receipt,
        });
    }
    let termination = if cells.len() == total_cells {
        SensitivityTermination::Completed
    } else {
        SensitivityTermination::Cancelled {
            evaluated_cells: cells.len(),
            total_cells,
        }
    };
    let thresholds = derive_thresholds(&axes, &cells, &termination);
    let input_digest = digest(&(
        SENSITIVITY_VERSION,
        request.contract.canonical_digest(),
        request.evidence_snapshot.evidence_digest.as_str(),
        request.scenario_key,
        &axes,
        &request.failure_policy,
        request.currency_scale,
        request.max_cells,
        request.cancel_after_cells,
    ));
    let output_digest = digest(&(
        SENSITIVITY_VERSION,
        input_digest.as_str(),
        cells
            .iter()
            .map(|cell| {
                (
                    &cell.assumptions_digest,
                    &cell.calculator_input_digest,
                    &cell.calculator_output_digest,
                    &cell.failures,
                )
            })
            .collect::<Vec<_>>(),
        &thresholds,
        &termination,
    ));
    Ok(SensitivityReport {
        sensitivity_version: SENSITIVITY_VERSION.into(),
        scenario_key: request.scenario_key.into(),
        band_semantics: "deterministic_scenario_bands_not_statistical_intervals".into(),
        axes,
        failure_policy: request.failure_policy.clone(),
        cells,
        thresholds,
        termination,
        input_digest,
        output_digest,
    })
}

fn validate_request(
    request: &SensitivityRequest<'_>,
) -> Result<Vec<SensitivityAxis>, SensitivityRefusal> {
    if request.scenario_key.trim().is_empty() || request.scenario_key.trim() != request.scenario_key
    {
        return Err(SensitivityRefusal::InvalidScenarioKey);
    }
    if !(1..=2).contains(&request.axes.len()) {
        return Err(SensitivityRefusal::AxisCount {
            supplied: request.axes.len(),
        });
    }
    let margin = parse_optional_policy_decimal(
        request.failure_policy.minimum_margin_ratio.as_deref(),
        "minimum_margin_ratio",
    )?;
    if margin.is_some_and(|value| value.is_negative()) {
        return Err(SensitivityRefusal::InvalidFailurePolicy {
            field: "minimum_margin_ratio".into(),
        });
    }
    let review_capacity = parse_optional_policy_decimal(
        request
            .failure_policy
            .maximum_active_review_seconds_per_window
            .as_deref(),
        "maximum_active_review_seconds_per_window",
    )?;
    if review_capacity.is_some_and(|value| value.is_negative()) {
        return Err(SensitivityRefusal::InvalidFailurePolicy {
            field: "maximum_active_review_seconds_per_window".into(),
        });
    }
    let mut axis_keys = BTreeSet::new();
    let mut axis_metrics = Vec::new();
    let mut total_cells = 1_usize;
    for axis in &request.axes {
        if axis.axis_key.trim().is_empty() || axis.axis_key.trim() != axis.axis_key {
            return Err(SensitivityRefusal::InvalidAxisValue {
                axis_key: axis.axis_key.clone(),
                point_key: String::new(),
            });
        }
        if !axis_keys.insert(axis.axis_key.clone()) {
            return Err(SensitivityRefusal::DuplicateAxisKey {
                axis_key: axis.axis_key.clone(),
            });
        }
        if axis.points.is_empty() {
            return Err(SensitivityRefusal::EmptyAxis {
                axis_key: axis.axis_key.clone(),
            });
        }
        if axis.points.len() > MAX_AXIS_POINTS {
            return Err(SensitivityRefusal::TooManyPoints {
                axis_key: axis.axis_key.clone(),
                supplied: axis.points.len(),
            });
        }
        total_cells = total_cells.saturating_mul(axis.points.len());
        let mut point_keys = BTreeSet::new();
        let mut metrics = BTreeSet::new();
        for point in &axis.points {
            if point.point_key.trim().is_empty()
                || point.point_key.trim() != point.point_key
                || !point_keys.insert(point.point_key.clone())
            {
                return Err(SensitivityRefusal::DuplicatePointKey {
                    axis_key: axis.axis_key.clone(),
                    point_key: point.point_key.clone(),
                });
            }
            let parsed = FixedDecimal::parse(&point.axis_value).ok_or_else(|| {
                SensitivityRefusal::InvalidAxisValue {
                    axis_key: axis.axis_key.clone(),
                    point_key: point.point_key.clone(),
                }
            })?;
            if parsed.canonical_string() != point.axis_value {
                return Err(SensitivityRefusal::InvalidAxisValue {
                    axis_key: axis.axis_key.clone(),
                    point_key: point.point_key.clone(),
                });
            }
            if axis.dimension == SensitivityDimension::ProcurementDelay {
                if point.procurement_delay_seconds.is_none() {
                    return Err(SensitivityRefusal::MissingProcurementDelay {
                        axis_key: axis.axis_key.clone(),
                        point_key: point.point_key.clone(),
                    });
                }
            } else if point.overrides.is_empty() {
                return Err(SensitivityRefusal::InvalidOverride {
                    axis_key: axis.axis_key.clone(),
                    point_key: point.point_key.clone(),
                    detail: "non-procurement points require an explicit typed override".into(),
                });
            }
            let mut point_metrics = BTreeSet::new();
            for item in &point.overrides {
                if item.source_id.trim().is_empty()
                    || !point_metrics.insert(item.metric.clone())
                    || FixedDecimal::parse(&item.decimal)
                        .is_none_or(|value| value.canonical_string() != item.decimal)
                {
                    return Err(SensitivityRefusal::InvalidOverride {
                        axis_key: axis.axis_key.clone(),
                        point_key: point.point_key.clone(),
                        detail: "override metric, decimal, or source identity is invalid".into(),
                    });
                }
                metrics.insert(item.metric.clone());
            }
        }
        axis_metrics.push(metrics);
    }
    if axis_metrics.len() == 2 {
        // Refuse if the two axes override ANY metric in common. The previous
        // `for ... { return }` returned unconditionally on its first iteration,
        // so it only ever inspected one element — clippy's `never_loop` denies
        // that shape, and it broke `cargo clippy --lib` repo-wide. `.next()` is
        // exactly what the loop did: `metrics` is a `BTreeSet`, so
        // `intersection` yields in sorted order and the element reported here
        // is the same deterministic one as before.
        if let Some(metric) = axis_metrics[0].intersection(&axis_metrics[1]).next() {
            return Err(SensitivityRefusal::OverlappingOverrides {
                metric: metric.clone(),
            });
        }
    }
    let allowed = request.max_cells.min(MAX_GRID_CELLS);
    if total_cells > allowed {
        return Err(SensitivityRefusal::ResourceLimit {
            requested: total_cells,
            allowed,
        });
    }
    Ok(request.axes.clone())
}

fn parse_optional_policy_decimal(
    value: Option<&str>,
    field: &str,
) -> Result<Option<FixedDecimal>, SensitivityRefusal> {
    value
        .map(|value| {
            FixedDecimal::parse(value)
                .filter(|parsed| parsed.canonical_string() == value)
                .ok_or_else(|| SensitivityRefusal::InvalidFailurePolicy {
                    field: field.into(),
                })
        })
        .transpose()
}

fn combinations(axes: &[SensitivityAxis]) -> Vec<Vec<ScenarioCoordinate>> {
    match axes {
        [axis] => axis
            .points
            .iter()
            .map(|point| vec![coordinate(axis, point)])
            .collect(),
        [left, right] => left
            .points
            .iter()
            .flat_map(|left_point| {
                right.points.iter().map(move |right_point| {
                    vec![coordinate(left, left_point), coordinate(right, right_point)]
                })
            })
            .collect(),
        _ => unreachable!("axis count validated"),
    }
}

fn coordinate(axis: &SensitivityAxis, point: &SensitivityPoint) -> ScenarioCoordinate {
    ScenarioCoordinate {
        axis_key: axis.axis_key.clone(),
        dimension: axis.dimension,
        point_key: point.point_key.clone(),
        band: point.band,
        axis_value: point.axis_value.clone(),
        unit: point.unit.clone(),
        overrides: point.overrides.clone(),
        procurement_delay_seconds: point.procurement_delay_seconds,
        discontinuous_from_previous: point.discontinuous_from_previous,
    }
}

fn apply_coordinates(
    contract: &mut WorkflowEconomicsContract,
    coordinates: &[ScenarioCoordinate],
) -> Result<(), SensitivityRefusal> {
    let mut by_metric: BTreeMap<_, _> = contract
        .inputs
        .iter_mut()
        .map(|input| (input.metric.clone(), input))
        .collect();
    for coordinate in coordinates {
        for item in &coordinate.overrides {
            let input = by_metric.get_mut(&item.metric).ok_or_else(|| {
                SensitivityRefusal::InvalidOverride {
                    axis_key: coordinate.axis_key.clone(),
                    point_key: coordinate.point_key.clone(),
                    detail: format!("contract has no {:?} input to override", item.metric),
                }
            })?;
            input.value = EvidenceValue::Known {
                decimal: item.decimal.clone(),
            };
            input.source.provenance = ProvenanceClass::OperatorSupplied;
            input.source.source_type = "sensitivity_axis".into();
            input.source.source_id = item.source_id.clone();
            input.source.derivation = None;
            input.confidence = Confidence::Low;
        }
    }
    Ok(())
}

fn evaluate_failures(
    contract: &WorkflowEconomicsContract,
    receipt: &CalculationReceipt,
    coordinates: &[ScenarioCoordinate],
    completeness: &CompletenessGrade,
    policy: &FailurePolicy,
) -> Result<Vec<FailureKind>, SensitivityRefusal> {
    let mut failures = BTreeSet::new();
    if output_decimal(receipt, OutputMetric::ContributionPerWorkflow)
        .is_none_or(|value| value.coefficient <= 0)
    {
        failures.insert(FailureKind::ContributionNonPositive);
    }
    if let Some(minimum) = parse_optional_policy_decimal(
        policy.minimum_margin_ratio.as_deref(),
        "minimum_margin_ratio",
    )? {
        if output_decimal(receipt, OutputMetric::GrossMarginRatio)
            .map(|value| compare(value, minimum))
            .transpose()?
            .is_none_or(|ordering| ordering == Ordering::Less)
        {
            failures.insert(FailureKind::MarginBelowTarget);
        }
    }
    if let Some(maximum) = policy.maximum_payback_seconds {
        if output_decimal(receipt, OutputMetric::PaybackSeconds)
            .map(|value| compare(value, FixedDecimal::from_u64(maximum)))
            .transpose()?
            .is_none_or(|ordering| ordering == Ordering::Greater)
        {
            failures.insert(FailureKind::PaybackBeyondTarget);
        }
    }
    if let Some(maximum) = parse_optional_policy_decimal(
        policy.maximum_active_review_seconds_per_window.as_deref(),
        "maximum_active_review_seconds_per_window",
    )? {
        // Matches the is_none_or shape of the checks above: a metric this
        // check cannot observe is treated as unresolved for this cell (a
        // failure), never as a reason to abort every other cell in the grid.
        let capacity_check = match (
            contract_decimal(contract, Metric::WorkflowVolume),
            contract_decimal(contract, Metric::ActiveHumanReviewSecondsPerWorkflow),
        ) {
            (Some(volume), Some(seconds)) => {
                let active_total = volume
                    .checked_mul(seconds)
                    .map_err(SensitivityRefusal::from)?;
                compare(active_total, maximum)? == Ordering::Greater
            }
            _ => true,
        };
        if capacity_check {
            failures.insert(FailureKind::ReviewCapacityExceeded);
        }
    }
    if policy.completeness == CompletenessRequirement::CompleteObserved
        && *completeness != CompletenessGrade::CompleteObserved
    {
        failures.insert(FailureKind::EvidenceCompletenessBelowPolicy);
    }
    if let Some(maximum) = policy.maximum_procurement_delay_seconds {
        if coordinates
            .iter()
            .filter_map(|coordinate| coordinate.procurement_delay_seconds)
            .any(|delay| delay > maximum)
        {
            failures.insert(FailureKind::ProcurementDelayBeyondLimit);
        }
    }
    Ok(failures.into_iter().collect())
}

/// `None` covers both an absent/unknown input and one that fails to parse —
/// same convention as [`output_decimal`], so a caller that cannot observe
/// this metric treats it as unresolved rather than aborting.
fn contract_decimal(contract: &WorkflowEconomicsContract, metric: Metric) -> Option<FixedDecimal> {
    contract
        .inputs
        .iter()
        .find(|input| input.metric == metric)
        .and_then(|input| match &input.value {
            EvidenceValue::Known { decimal } => FixedDecimal::parse(decimal),
            EvidenceValue::Unknown { .. } => None,
        })
}

fn output_decimal(receipt: &CalculationReceipt, metric: OutputMetric) -> Option<FixedDecimal> {
    receipt
        .outputs
        .iter()
        .find(|output| output.metric == metric)
        .and_then(|output| match &output.value {
            EvidenceValue::Known { decimal } => FixedDecimal::parse(decimal),
            EvidenceValue::Unknown { .. } => None,
        })
}

fn compare(left: FixedDecimal, right: FixedDecimal) -> Result<Ordering, SensitivityRefusal> {
    left.checked_sub(right)
        .map(|difference| difference.coefficient.cmp(&0))
        .map_err(SensitivityRefusal::from)
}

fn derive_thresholds(
    axes: &[SensitivityAxis],
    cells: &[SensitivityCell],
    termination: &SensitivityTermination,
) -> Vec<FailureThreshold> {
    let failures = [
        FailureKind::ContributionNonPositive,
        FailureKind::MarginBelowTarget,
        FailureKind::PaybackBeyondTarget,
        FailureKind::ReviewCapacityExceeded,
        FailureKind::EvidenceCompletenessBelowPolicy,
        FailureKind::ProcurementDelayBeyondLimit,
    ];
    if axes.len() != 1 {
        return failures
            .into_iter()
            .map(|failure| FailureThreshold {
                axis_key: axes
                    .first()
                    .map(|axis| axis.axis_key.clone())
                    .unwrap_or_default(),
                dimension: axes
                    .first()
                    .map(|axis| axis.dimension)
                    .unwrap_or(SensitivityDimension::WorkflowVolume),
                failure,
                status: ThresholdStatus::NotApplicableTwoWay,
            })
            .collect();
    }
    let axis = &axes[0];
    failures
        .into_iter()
        .map(|failure| {
            let status = if !matches!(termination, SensitivityTermination::Completed) {
                ThresholdStatus::Incomplete
            } else {
                threshold_status(axis, cells, failure)
            };
            FailureThreshold {
                axis_key: axis.axis_key.clone(),
                dimension: axis.dimension,
                failure,
                status,
            }
        })
        .collect()
}

fn threshold_status(
    axis: &SensitivityAxis,
    cells: &[SensitivityCell],
    failure: FailureKind,
) -> ThresholdStatus {
    let mut saw_increase = false;
    let mut saw_decrease = false;
    for pair in axis.points.windows(2) {
        let Some(left) = FixedDecimal::parse(&pair[0].axis_value) else {
            return ThresholdStatus::NonMonotonic;
        };
        let Some(right) = FixedDecimal::parse(&pair[1].axis_value) else {
            return ThresholdStatus::NonMonotonic;
        };
        match compare(right, left) {
            Ok(Ordering::Greater) => saw_increase = true,
            Ok(Ordering::Less) => saw_decrease = true,
            Ok(Ordering::Equal) | Err(_) => return ThresholdStatus::NonMonotonic,
        }
    }
    if saw_increase && saw_decrease {
        return ThresholdStatus::NonMonotonic;
    }
    let states: Vec<_> = cells
        .iter()
        .map(|cell| cell.failures.contains(&failure))
        .collect();
    let transitions: Vec<_> = states
        .windows(2)
        .enumerate()
        .filter(|(_, pair)| pair[0] != pair[1])
        .map(|(index, _)| index)
        .collect();
    match transitions.as_slice() {
        [] if states.first() == Some(&true) => ThresholdStatus::AlwaysFail,
        [] => ThresholdStatus::NeverFail,
        [index] if axis.points[index + 1].discontinuous_from_previous => {
            ThresholdStatus::Discontinuous {
                left_value: axis.points[*index].axis_value.clone(),
                right_value: axis.points[index + 1].axis_value.clone(),
            }
        }
        [index] => ThresholdStatus::Crossed {
            left_value: axis.points[*index].axis_value.clone(),
            left_failed: states[*index],
            right_value: axis.points[index + 1].axis_value.clone(),
            right_failed: states[index + 1],
        },
        _ => ThresholdStatus::NonMonotonic,
    }
}

fn cell_scenario_key(base: &str, coordinates: &[ScenarioCoordinate]) -> String {
    let suffix = coordinates
        .iter()
        .map(|coordinate| format!("{}={}", coordinate.axis_key, coordinate.point_key))
        .collect::<Vec<_>>()
        .join(";");
    format!("{base}:{suffix}")
}

fn digest<T: Serialize>(value: &T) -> String {
    let bytes = serde_json::to_vec(value).expect("sensitivity values serialize");
    format!("sha256:{:x}", Sha256::digest(bytes))
}

#[cfg(test)]
#[path = "sensitivity/tests.rs"]
mod tests;
