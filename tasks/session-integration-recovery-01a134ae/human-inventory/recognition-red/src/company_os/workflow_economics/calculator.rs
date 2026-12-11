//! Fixed-point workflow unit-economics calculator.
//!
//! The calculator consumes a validated typed contract and an immutable evidence
//! snapshot. It never accepts model-authored arithmetic and has no execution,
//! approval, pricing, or dispatch authority.

use super::evidence::WorkflowEvidenceSnapshot;
use super::{
    CalculationAuthority, CalculationReceipt, Confidence, ContractRefusal, EconomicInput,
    EconomicOutput, EvidenceValue, Metric, OutputDerivation, OutputMetric, Unit, UnknownReason,
    WorkflowEconomicsContract, FORMULA_VERSION,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

pub const CALCULATOR_RECEIPT_VERSION: &str = "workflow-economics.calculation.v1";
const INTERNAL_SCALE: u32 = 12;
const RATIO_SCALE: u32 = 6;

#[derive(Debug)]
pub struct CalculatorRequest<'a> {
    pub contract: &'a WorkflowEconomicsContract,
    pub evidence_snapshot: &'a WorkflowEvidenceSnapshot,
    pub scenario_key: &'a str,
    pub calculated_at: DateTime<Utc>,
    /// Number of minor-unit decimal places used for monetary outputs.
    pub currency_scale: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "code", rename_all = "snake_case")]
pub enum CalculatorRefusal {
    Contract { refusal: ContractRefusal },
    InvalidScenarioKey,
    InvalidCurrencyScale { supplied: u32 },
    SnapshotIdentityMismatch { field: String },
    InvalidSnapshotDigest,
    IncompleteAttribution { exclusion_codes: Vec<String> },
    InconsistentOutcomeCounts,
    EvidenceAfterAsOf { source_id: String },
    InvalidCredit { source_id: String },
    NegativeOrdinaryInput { metric: Metric },
    FractionalWorkflowVolume,
    DecimalOutOfRange { metric: Metric },
    ArithmeticOverflow,
}

impl From<ContractRefusal> for CalculatorRefusal {
    fn from(refusal: ContractRefusal) -> Self {
        Self::Contract { refusal }
    }
}

pub(crate) mod fixed_decimal;
use fixed_decimal::{FixedDecimal, Rounding};

pub fn calculate(request: &CalculatorRequest<'_>) -> Result<CalculationReceipt, CalculatorRefusal> {
    let assessment = request.contract.require_calculable()?;
    if request.scenario_key.trim().is_empty() || request.scenario_key.trim() != request.scenario_key
    {
        return Err(CalculatorRefusal::InvalidScenarioKey);
    }
    if request.currency_scale > 9 {
        return Err(CalculatorRefusal::InvalidCurrencyScale {
            supplied: request.currency_scale,
        });
    }
    validate_snapshot(request.contract, request.evidence_snapshot)?;

    let inputs: BTreeMap<_, _> = request
        .contract
        .inputs
        .iter()
        .map(|input| (input.metric.clone(), input))
        .collect();
    let volume = decimal_input(&inputs, Metric::WorkflowVolume)?;
    if volume.scale != 0 {
        return Err(CalculatorRefusal::FractionalWorkflowVolume);
    }
    let customer_value = decimal_input(&inputs, Metric::CustomerValuePerWorkflow)?;
    let base_variable_cost = decimal_input(&inputs, Metric::VariableCostPerWorkflow)?;
    let fixed_cost = decimal_input(&inputs, Metric::FixedCostPerWindow)?;
    let review_seconds = decimal_input(&inputs, Metric::ActiveHumanReviewSecondsPerWorkflow)?;
    let labor_rate = decimal_input(&inputs, Metric::LoadedHumanLaborCostPerHour)?;
    for (metric, value) in [
        (Metric::WorkflowVolume, volume),
        (Metric::CustomerValuePerWorkflow, customer_value),
        (Metric::VariableCostPerWorkflow, base_variable_cost),
        (Metric::FixedCostPerWindow, fixed_cost),
        (Metric::ActiveHumanReviewSecondsPerWorkflow, review_seconds),
        (Metric::LoadedHumanLaborCostPerHour, labor_rate),
    ] {
        if value.is_negative() {
            return Err(CalculatorRefusal::NegativeOrdinaryInput { metric });
        }
    }

    let hours_divisor = FixedDecimal::from_u64(3_600);
    let human_cost_per_workflow = review_seconds.checked_mul(labor_rate)?.checked_div(
        hours_divisor,
        INTERNAL_SCALE,
        Rounding::HalfEven,
    )?;
    let loaded_variable_cost = base_variable_cost.checked_add(human_cost_per_workflow)?;
    let revenue = volume.checked_mul(customer_value)?;
    let base_variable_total = volume.checked_mul(base_variable_cost)?;
    let human_cost_total = volume.checked_mul(human_cost_per_workflow)?;
    let variable_cost_total = base_variable_total.checked_add(human_cost_total)?;
    let total_cost = fixed_cost.checked_add(variable_cost_total)?;
    let contribution_per_workflow = customer_value.checked_sub(loaded_variable_cost)?;
    let contribution_total = volume.checked_mul(contribution_per_workflow)?;
    let operating_surplus = revenue.checked_sub(total_cost)?;

    let input_digest = calculator_input_digest(
        &assessment.input_digest,
        &request.evidence_snapshot.evidence_digest,
        request.scenario_key,
        request.currency_scale,
    );
    let mut source_ids: Vec<_> = request
        .contract
        .inputs
        .iter()
        .map(|input| input.source.source_id.clone())
        .collect();
    source_ids.push(format!(
        "workflow_evidence_snapshot:{}",
        request.evidence_snapshot.evidence_digest
    ));
    source_ids.sort();
    source_ids.dedup();
    let confidence = weakest_confidence(request.contract.inputs.iter());
    let money = || Unit::Money {
        currency: request.contract.reporting_currency.clone(),
    };
    let mut outputs = Vec::new();

    push_known(
        &mut outputs,
        OutputMetric::RevenueOrValue,
        revenue,
        money(),
        request,
        confidence.clone(),
        &input_digest,
        &source_ids,
        "revenue_or_value = workflow_volume × customer_value_per_workflow",
        request.currency_scale,
        Rounding::HalfEven,
    )?;
    push_known(
        &mut outputs,
        OutputMetric::BaseVariableCostPerWorkflow,
        base_variable_cost,
        money(),
        request,
        confidence.clone(),
        &input_digest,
        &source_ids,
        "base_variable_cost_per_workflow = declared settled base variable cost",
        request.currency_scale,
        Rounding::HalfEven,
    )?;
    push_known(
        &mut outputs,
        OutputMetric::ActiveHumanCostPerWorkflow,
        human_cost_per_workflow,
        money(),
        request,
        confidence.clone(),
        &input_digest,
        &source_ids,
        "active_human_cost_per_workflow = active_review_seconds × loaded_labor_rate / 3600",
        request.currency_scale,
        Rounding::HalfEven,
    )?;
    push_known(
        &mut outputs,
        OutputMetric::ActiveHumanCostTotal,
        human_cost_total,
        money(),
        request,
        confidence.clone(),
        &input_digest,
        &source_ids,
        "active_human_cost_total = workflow_volume × active_human_cost_per_workflow",
        request.currency_scale,
        Rounding::HalfEven,
    )?;
    push_known(
        &mut outputs,
        OutputMetric::FullyLoadedVariableCostPerWorkflow,
        loaded_variable_cost,
        money(),
        request,
        confidence.clone(),
        &input_digest,
        &source_ids,
        "fully_loaded_variable_cost_per_workflow = base_variable_cost + active_human_cost",
        request.currency_scale,
        Rounding::HalfEven,
    )?;
    push_known(
        &mut outputs,
        OutputMetric::VariableCostTotal,
        variable_cost_total,
        money(),
        request,
        confidence.clone(),
        &input_digest,
        &source_ids,
        "variable_cost_total = workflow_volume × fully_loaded_variable_cost_per_workflow",
        request.currency_scale,
        Rounding::HalfEven,
    )?;
    push_known(
        &mut outputs,
        OutputMetric::FixedCostTotal,
        fixed_cost,
        money(),
        request,
        confidence.clone(),
        &input_digest,
        &source_ids,
        "fixed_cost_total = fixed_cost_per_window",
        request.currency_scale,
        Rounding::HalfEven,
    )?;
    push_known(
        &mut outputs,
        OutputMetric::TotalCost,
        total_cost,
        money(),
        request,
        confidence.clone(),
        &input_digest,
        &source_ids,
        "total_cost = fixed_cost_total + variable_cost_total",
        request.currency_scale,
        Rounding::HalfEven,
    )?;

    push_cost_per_observed_ratio(
        &mut outputs,
        OutputMetric::CostPerAttemptedWorkflow,
        total_cost,
        volume,
        request.evidence_snapshot.evidence.successful_runs,
        request.evidence_snapshot.evidence.attempted_runs,
        request,
        confidence.clone(),
        &input_digest,
        &source_ids,
        "cost_per_attempted_workflow = total_cost × observed_successes / (scenario_volume × observed_attempts)",
    )?;
    push_cost_per_observed_ratio(
        &mut outputs,
        OutputMetric::CostPerTerminalWorkflow,
        total_cost,
        volume,
        request.evidence_snapshot.evidence.successful_runs,
        request.evidence_snapshot.evidence.terminal_runs,
        request,
        confidence.clone(),
        &input_digest,
        &source_ids,
        "cost_per_terminal_workflow = total_cost × observed_successes / (scenario_volume × observed_terminal_runs)",
    )?;
    push_optional_division(
        &mut outputs,
        OutputMetric::CostPerSuccessfulWorkflow,
        total_cost,
        volume,
        money(),
        request,
        confidence.clone(),
        &input_digest,
        &source_ids,
        "cost_per_successful_workflow = total_cost / scenario_workflow_volume",
        request.currency_scale,
        Rounding::HalfEven,
    )?;
    push_known(
        &mut outputs,
        OutputMetric::CustomerValuePerSuccessfulWorkflow,
        customer_value,
        money(),
        request,
        confidence.clone(),
        &input_digest,
        &source_ids,
        "customer_value_per_successful_workflow = declared customer value per workflow",
        request.currency_scale,
        Rounding::HalfEven,
    )?;
    push_known(
        &mut outputs,
        OutputMetric::ContributionPerWorkflow,
        contribution_per_workflow,
        money(),
        request,
        confidence.clone(),
        &input_digest,
        &source_ids,
        "contribution_per_workflow = customer_value - fully_loaded_variable_cost",
        request.currency_scale,
        Rounding::HalfEven,
    )?;
    push_known(
        &mut outputs,
        OutputMetric::ContributionTotal,
        contribution_total,
        money(),
        request,
        confidence.clone(),
        &input_digest,
        &source_ids,
        "contribution_total = workflow_volume × contribution_per_workflow",
        request.currency_scale,
        Rounding::HalfEven,
    )?;
    push_known(
        &mut outputs,
        OutputMetric::OperatingSurplus,
        operating_surplus,
        money(),
        request,
        confidence.clone(),
        &input_digest,
        &source_ids,
        "operating_surplus = revenue_or_value - total_cost",
        request.currency_scale,
        Rounding::HalfEven,
    )?;
    push_optional_division(
        &mut outputs,
        OutputMetric::GrossMarginRatio,
        operating_surplus,
        revenue,
        Unit::Ratio,
        request,
        confidence.clone(),
        &input_digest,
        &source_ids,
        "gross_margin_ratio = operating_surplus / revenue_or_value",
        RATIO_SCALE,
        Rounding::HalfEven,
    )?;

    if volume.is_zero() {
        push_unknown(
            &mut outputs,
            OutputMetric::BreakEvenPrice,
            money(),
            request,
            confidence.clone(),
            &input_digest,
            &source_ids,
            "break_even_price = fully_loaded_variable_cost + fixed_cost / workflow_volume",
            "zero_denominator",
        );
    } else {
        let break_even_price = loaded_variable_cost.checked_add(fixed_cost.checked_div(
            volume,
            INTERNAL_SCALE,
            Rounding::Ceiling,
        )?)?;
        push_known(
            &mut outputs,
            OutputMetric::BreakEvenPrice,
            break_even_price,
            money(),
            request,
            confidence.clone(),
            &input_digest,
            &source_ids,
            "break_even_price = fully_loaded_variable_cost + fixed_cost / workflow_volume",
            request.currency_scale,
            Rounding::Ceiling,
        )?;
    }

    if contribution_per_workflow.coefficient > 0 {
        let break_even_volume =
            fixed_cost.checked_div(contribution_per_workflow, 0, Rounding::Ceiling)?;
        push_known(
            &mut outputs,
            OutputMetric::BreakEvenVolume,
            break_even_volume,
            Unit::Count {
                entity: "workflow".into(),
            },
            request,
            confidence.clone(),
            &input_digest,
            &source_ids,
            "break_even_volume = ceil(fixed_cost / contribution_per_workflow)",
            0,
            Rounding::Ceiling,
        )?;
    } else if contribution_per_workflow.is_zero() && fixed_cost.is_zero() {
        push_known(
            &mut outputs,
            OutputMetric::BreakEvenVolume,
            FixedDecimal::ZERO,
            Unit::Count {
                entity: "workflow".into(),
            },
            request,
            confidence.clone(),
            &input_digest,
            &source_ids,
            "break_even_volume = 0 when fixed cost and contribution are both zero",
            0,
            Rounding::Ceiling,
        )?;
    } else {
        push_unknown(
            &mut outputs,
            OutputMetric::BreakEvenVolume,
            Unit::Count {
                entity: "workflow".into(),
            },
            request,
            confidence.clone(),
            &input_digest,
            &source_ids,
            "break_even_volume = ceil(fixed_cost / contribution_per_workflow)",
            "non_positive_contribution",
        );
    }

    if fixed_cost.is_zero() {
        push_known(
            &mut outputs,
            OutputMetric::PaybackSeconds,
            FixedDecimal::ZERO,
            Unit::Seconds,
            request,
            confidence,
            &input_digest,
            &source_ids,
            "payback_seconds = 0 when fixed cost is zero",
            0,
            Rounding::Ceiling,
        )?;
    } else if contribution_total.coefficient > 0 {
        let window_seconds = (request.contract.observation.ends_at
            - request.contract.observation.starts_at)
            .num_seconds() as u64;
        let payback = fixed_cost
            .checked_mul(FixedDecimal::from_u64(window_seconds))?
            .checked_div(contribution_total, 0, Rounding::Ceiling)?;
        push_known(
            &mut outputs,
            OutputMetric::PaybackSeconds,
            payback,
            Unit::Seconds,
            request,
            confidence,
            &input_digest,
            &source_ids,
            "payback_seconds = ceil(fixed_cost × observation_window_seconds / contribution_total)",
            0,
            Rounding::Ceiling,
        )?;
    } else {
        push_unknown(
            &mut outputs,
            OutputMetric::PaybackSeconds,
            Unit::Seconds,
            request,
            confidence,
            &input_digest,
            &source_ids,
            "payback_seconds = fixed_cost × observation_window_seconds / contribution_total",
            if volume.is_zero() {
                "zero_volume"
            } else {
                "non_positive_contribution"
            },
        );
    }

    let output_digest = digest(&(
        CALCULATOR_RECEIPT_VERSION,
        request.contract.identity.company_id,
        request.contract.identity.workflow_key.as_str(),
        request.contract.identity.workflow_version.as_str(),
        request.scenario_key,
        FORMULA_VERSION,
        input_digest.as_str(),
        request.evidence_snapshot.evidence_digest.as_str(),
        request.contract.reporting_currency.as_str(),
        &outputs,
    ));
    Ok(CalculationReceipt {
        receipt_version: CALCULATOR_RECEIPT_VERSION.into(),
        company_id: request.contract.identity.company_id,
        workflow_key: request.contract.identity.workflow_key.clone(),
        workflow_version: request.contract.identity.workflow_version.clone(),
        scenario_key: request.scenario_key.into(),
        formula_version: FORMULA_VERSION.into(),
        input_digest,
        evidence_snapshot_digest: request.evidence_snapshot.evidence_digest.clone(),
        output_digest,
        reporting_currency: request.contract.reporting_currency.clone(),
        observation_as_of: request.contract.observation.as_of,
        calculated_at: request.calculated_at,
        calculation_authority: CalculationAuthority::DeterministicEngine,
        outputs,
    })
}

fn decimal_input(
    inputs: &BTreeMap<Metric, &EconomicInput>,
    metric: Metric,
) -> Result<FixedDecimal, CalculatorRefusal> {
    let decimal = match &inputs[&metric].value {
        EvidenceValue::Known { decimal } => decimal,
        EvidenceValue::Unknown { .. } => unreachable!("require_calculable rejected unknown input"),
    };
    FixedDecimal::parse(decimal).ok_or(CalculatorRefusal::DecimalOutOfRange { metric })
}

fn validate_snapshot(
    contract: &WorkflowEconomicsContract,
    snapshot: &WorkflowEvidenceSnapshot,
) -> Result<(), CalculatorRefusal> {
    for (field, matches) in [
        (
            "company_id",
            snapshot.company_id == contract.identity.company_id,
        ),
        (
            "workflow_key",
            snapshot.workflow_key == contract.identity.workflow_key,
        ),
        (
            "workflow_version",
            snapshot.workflow_version == contract.identity.workflow_version,
        ),
        (
            "starts_at",
            snapshot.starts_at == contract.observation.starts_at,
        ),
        ("ends_at", snapshot.ends_at == contract.observation.ends_at),
        ("as_of", snapshot.as_of == contract.observation.as_of),
        (
            "reporting_currency",
            snapshot.reporting_currency == contract.reporting_currency,
        ),
    ] {
        if !matches {
            return Err(CalculatorRefusal::SnapshotIdentityMismatch {
                field: field.into(),
            });
        }
    }
    if snapshot.snapshot_id.is_nil()
        || snapshot.workflow_id.is_nil()
        || !snapshot.has_valid_digests()
    {
        return Err(CalculatorRefusal::InvalidSnapshotDigest);
    }
    let evidence = &snapshot.evidence;
    if evidence.successful_runs > evidence.terminal_runs
        || evidence.failed_runs > evidence.terminal_runs
        || evidence.cancelled_runs > evidence.terminal_runs
        || evidence.successful_runs + evidence.failed_runs + evidence.cancelled_runs
            != evidence.terminal_runs
        || evidence.terminal_runs > evidence.attempted_runs
        || evidence.outcomes.len() as u64 != evidence.terminal_runs
    {
        return Err(CalculatorRefusal::InconsistentOutcomeCounts);
    }
    if !snapshot.quality.exclusions.is_empty()
        || snapshot.quality.unresolved_spend_count > 0
        || snapshot.quality.mixed_unit_spend_count > 0
        || snapshot.quality.source_digest_mismatch_count > 0
    {
        let mut exclusion_codes: Vec<_> = snapshot
            .quality
            .exclusions
            .iter()
            .map(|item| item.code.clone())
            .collect();
        exclusion_codes.sort();
        exclusion_codes.dedup();
        return Err(CalculatorRefusal::IncompleteAttribution { exclusion_codes });
    }
    let mut net_spend = FixedDecimal::ZERO;
    for spend in &evidence.spend {
        if spend.currency != contract.reporting_currency {
            return Err(CalculatorRefusal::SnapshotIdentityMismatch {
                field: "spend.currency".into(),
            });
        }
        if spend.occurred_at > snapshot.as_of {
            return Err(CalculatorRefusal::EvidenceAfterAsOf {
                source_id: spend.spend_event_id.to_string(),
            });
        }
        let amount =
            FixedDecimal::parse(&spend.amount).ok_or(CalculatorRefusal::InvalidCredit {
                source_id: spend.spend_event_id.to_string(),
            })?;
        if amount.is_negative()
            && !["credit", "refund", "adjustment"]
                .iter()
                .any(|token| spend.kind.to_ascii_lowercase().contains(token))
        {
            return Err(CalculatorRefusal::InvalidCredit {
                source_id: spend.spend_event_id.to_string(),
            });
        }
        net_spend = net_spend.checked_add(amount)?;
    }
    if net_spend.is_negative() {
        return Err(CalculatorRefusal::InvalidCredit {
            source_id: "net_spend".into(),
        });
    }
    Ok(())
}

fn weakest_confidence<'a>(inputs: impl Iterator<Item = &'a EconomicInput>) -> Confidence {
    inputs
        .map(|input| input.confidence.clone())
        .min_by_key(confidence_rank)
        .unwrap_or(Confidence::Unknown)
}

fn confidence_rank(confidence: &Confidence) -> u8 {
    match confidence {
        Confidence::Unknown => 0,
        Confidence::Low => 1,
        Confidence::Medium => 2,
        Confidence::High => 3,
        Confidence::Verified => 4,
    }
}

#[allow(clippy::too_many_arguments)]
fn push_known(
    outputs: &mut Vec<EconomicOutput>,
    metric: OutputMetric,
    value: FixedDecimal,
    unit: Unit,
    request: &CalculatorRequest<'_>,
    confidence: Confidence,
    input_digest: &str,
    source_ids: &[String],
    explanation: &str,
    scale: u32,
    rounding: Rounding,
) -> Result<(), CalculatorRefusal> {
    let rounded = value.quantized(scale, rounding)?;
    outputs.push(EconomicOutput {
        metric,
        value: EvidenceValue::Known {
            decimal: rounded.canonical_string(),
        },
        unit,
        as_of: request.contract.observation.as_of,
        confidence,
        derivation: OutputDerivation {
            formula_version: FORMULA_VERSION.into(),
            input_digest: input_digest.into(),
            input_source_ids: source_ids.to_vec(),
        },
        explanation: explanation.into(),
        rounding_policy: match rounding {
            Rounding::HalfEven => format!("half_even_at_scale_{scale}"),
            Rounding::Ceiling => format!("ceiling_at_scale_{scale}"),
        },
    });
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn push_unknown(
    outputs: &mut Vec<EconomicOutput>,
    metric: OutputMetric,
    unit: Unit,
    request: &CalculatorRequest<'_>,
    confidence: Confidence,
    input_digest: &str,
    source_ids: &[String],
    explanation: &str,
    detail: &str,
) {
    outputs.push(EconomicOutput {
        metric,
        value: EvidenceValue::Unknown {
            reason: UnknownReason::NotApplicable,
            detail: detail.into(),
        },
        unit,
        as_of: request.contract.observation.as_of,
        confidence,
        derivation: OutputDerivation {
            formula_version: FORMULA_VERSION.into(),
            input_digest: input_digest.into(),
            input_source_ids: source_ids.to_vec(),
        },
        explanation: explanation.into(),
        rounding_policy: "not_applicable".into(),
    });
}

#[allow(clippy::too_many_arguments)]
fn push_optional_division(
    outputs: &mut Vec<EconomicOutput>,
    metric: OutputMetric,
    numerator: FixedDecimal,
    denominator: FixedDecimal,
    unit: Unit,
    request: &CalculatorRequest<'_>,
    confidence: Confidence,
    input_digest: &str,
    source_ids: &[String],
    explanation: &str,
    scale: u32,
    rounding: Rounding,
) -> Result<(), CalculatorRefusal> {
    if denominator.is_zero() {
        push_unknown(
            outputs,
            metric,
            unit,
            request,
            confidence,
            input_digest,
            source_ids,
            explanation,
            "zero_denominator",
        );
        return Ok(());
    }
    let value = numerator.checked_div(denominator, scale, rounding)?;
    push_known(
        outputs,
        metric,
        value,
        unit,
        request,
        confidence,
        input_digest,
        source_ids,
        explanation,
        scale,
        rounding,
    )
}

#[allow(clippy::too_many_arguments)]
fn push_cost_per_observed_ratio(
    outputs: &mut Vec<EconomicOutput>,
    metric: OutputMetric,
    total_cost: FixedDecimal,
    scenario_volume: FixedDecimal,
    observed_successes: u64,
    observed_denominator: u64,
    request: &CalculatorRequest<'_>,
    confidence: Confidence,
    input_digest: &str,
    source_ids: &[String],
    explanation: &str,
) -> Result<(), CalculatorRefusal> {
    let money = Unit::Money {
        currency: request.contract.reporting_currency.clone(),
    };
    if scenario_volume.is_zero() || observed_successes == 0 || observed_denominator == 0 {
        push_unknown(
            outputs,
            metric,
            money,
            request,
            confidence,
            input_digest,
            source_ids,
            explanation,
            "zero_denominator",
        );
        return Ok(());
    }
    let numerator = total_cost.checked_mul(FixedDecimal::from_u64(observed_successes))?;
    let denominator = scenario_volume.checked_mul(FixedDecimal::from_u64(observed_denominator))?;
    let value = numerator.checked_div(denominator, request.currency_scale, Rounding::HalfEven)?;
    push_known(
        outputs,
        metric,
        value,
        money,
        request,
        confidence,
        input_digest,
        source_ids,
        explanation,
        request.currency_scale,
        Rounding::HalfEven,
    )
}

fn calculator_input_digest(
    contract_digest: &str,
    snapshot_digest: &str,
    scenario_key: &str,
    currency_scale: u32,
) -> String {
    digest(&(
        "workflow-economics.calculator-input.v1",
        contract_digest,
        snapshot_digest,
        scenario_key,
        currency_scale,
    ))
}

fn digest<T: Serialize>(value: &T) -> String {
    let bytes = serde_json::to_vec(value).expect("calculator values are serializable");
    format!("sha256:{:x}", Sha256::digest(bytes))
}

#[cfg(test)]
#[path = "calculator/tests.rs"]
mod tests;
