use super::*;
use crate::company_os::workflow_economics::evidence::{
    snapshot_digests, EvidenceSnapshotRequest, SnapshotEvidence, SnapshotExclusion,
    SnapshotQuality, SpendLineage,
};
use crate::company_os::workflow_economics::{
    CohortDefinition, EvidenceSource, ObservationWindow, ProvenanceClass, WorkflowIdentity,
    CONTRACT_VERSION,
};
use chrono::{Duration, TimeZone};
use uuid::Uuid;

fn ts(day: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 7, day, 0, 0, 0).unwrap()
}

fn known(metric: Metric, decimal: &str, unit: Unit, source: &str) -> EconomicInput {
    EconomicInput {
        metric,
        value: EvidenceValue::Known {
            decimal: decimal.into(),
        },
        unit,
        source: EvidenceSource {
            provenance: ProvenanceClass::Observed,
            source_type: "fixture".into(),
            source_id: source.into(),
            derivation: None,
        },
        as_of: ts(28),
        confidence: Confidence::Verified,
    }
}

fn contract() -> WorkflowEconomicsContract {
    let company_id = Uuid::from_u128(1);
    let money = || Unit::Money {
        currency: "USD".into(),
    };
    WorkflowEconomicsContract {
        contract_version: CONTRACT_VERSION.into(),
        formula_version: FORMULA_VERSION.into(),
        identity: WorkflowIdentity {
            company_id,
            workflow_key: "invoice_reconciliation".into(),
            workflow_version: "v3".into(),
        },
        observation: ObservationWindow {
            starts_at: ts(1),
            ends_at: ts(28),
            as_of: ts(29),
            cohort: CohortDefinition::CompletedRuns,
        },
        reporting_currency: "USD".into(),
        inputs: vec![
            known(
                Metric::WorkflowVolume,
                "1000",
                Unit::Count {
                    entity: "workflow".into(),
                },
                "snapshot:volume",
            ),
            known(
                Metric::CustomerValuePerWorkflow,
                "4.5",
                money(),
                "contract:value",
            ),
            known(
                Metric::VariableCostPerWorkflow,
                "1.25",
                money(),
                "snapshot:spend",
            ),
            known(
                Metric::FixedCostPerWindow,
                "800",
                money(),
                "allocation:fixed",
            ),
            known(
                Metric::ActiveHumanReviewSecondsPerWorkflow,
                "30",
                Unit::Seconds,
                "review:active",
            ),
            known(
                Metric::LoadedHumanLaborCostPerHour,
                "36",
                money(),
                "assumption:labor-rate",
            ),
        ],
    }
}

fn snapshot() -> WorkflowEvidenceSnapshot {
    let request = EvidenceSnapshotRequest {
        company_id: Uuid::from_u128(1),
        workflow_key: "invoice_reconciliation".into(),
        workflow_version: "v3".into(),
        starts_at: ts(1),
        ends_at: ts(28),
        as_of: ts(29),
        cohort_key: "completed".into(),
        reporting_currency: "USD".into(),
    };
    let evidence = SnapshotEvidence {
        admitted_runs: 1_200,
        attempted_runs: 1_200,
        terminal_runs: 1_100,
        successful_runs: 1_000,
        failed_runs: 80,
        cancelled_runs: 20,
        retried_runs: 100,
        recovered_runs: 20,
        reconciled_runs: 10,
        reopened_generations: 5,
        censored_runs: 100,
        outcomes: (0..1_100)
            .map(
                |index| crate::company_os::workflow_economics::evidence::OutcomeLineage {
                    event_id: Uuid::from_u128(10_000 + index),
                    task_id: Uuid::from_u128(20_000 + index),
                    run_id: Uuid::from_u128(30_000 + index),
                    terminal_generation: 1,
                    outcome: if index < 1_000 {
                        "success"
                    } else if index < 1_080 {
                        "failure"
                    } else {
                        "cancelled"
                    }
                    .into(),
                    outcome_code: "fixture".into(),
                    source_table: "fixture".into(),
                    source_id: Uuid::from_u128(40_000 + index),
                    source_digest: "a".repeat(64),
                    occurred_at: ts(20),
                    reconciled: false,
                },
            )
            .collect(),
        spend: vec![],
    };
    let quality = SnapshotQuality {
        latest_source_at: Some(ts(20)),
        outcome_source_count: 1_100,
        spend_source_count: 0,
        exclusions: vec![],
        unresolved_spend_count: 0,
        mixed_unit_spend_count: 0,
        source_digest_mismatch_count: 0,
    };
    let (request_digest, evidence_digest) = snapshot_digests(&request, &evidence, &quality);
    WorkflowEvidenceSnapshot {
        snapshot_id: Uuid::from_u128(2),
        company_id: request.company_id,
        workflow_id: Uuid::from_u128(3),
        workflow_key: request.workflow_key,
        workflow_version: request.workflow_version,
        starts_at: request.starts_at,
        ends_at: request.ends_at,
        as_of: request.as_of,
        cohort_key: request.cohort_key,
        reporting_currency: request.reporting_currency,
        request_digest,
        evidence_digest,
        evidence,
        quality,
    }
}

fn refresh(snapshot: &mut WorkflowEvidenceSnapshot) {
    let (request_digest, evidence_digest) = snapshot.recomputed_digests();
    snapshot.request_digest = request_digest;
    snapshot.evidence_digest = evidence_digest;
}

fn run(
    contract: &WorkflowEconomicsContract,
    snapshot: &WorkflowEvidenceSnapshot,
) -> Result<CalculationReceipt, CalculatorRefusal> {
    calculate(&CalculatorRequest {
        contract,
        evidence_snapshot: snapshot,
        scenario_key: "baseline",
        calculated_at: ts(29),
        currency_scale: 2,
    })
}

fn decimal(receipt: &CalculationReceipt, metric: OutputMetric) -> &str {
    let output = receipt
        .outputs
        .iter()
        .find(|item| item.metric == metric)
        .unwrap();
    match &output.value {
        EvidenceValue::Known { decimal } => decimal,
        EvidenceValue::Unknown { detail, .. } => panic!("expected known output, got {detail}"),
    }
}

fn unknown(receipt: &CalculationReceipt, metric: OutputMetric) -> &str {
    let output = receipt
        .outputs
        .iter()
        .find(|item| item.metric == metric)
        .unwrap();
    match &output.value {
        EvidenceValue::Unknown { detail, .. } => detail,
        EvidenceValue::Known { decimal } => panic!("expected unknown output, got {decimal}"),
    }
}

fn set(contract: &mut WorkflowEconomicsContract, metric: Metric, value: &str) {
    contract
        .inputs
        .iter_mut()
        .find(|item| item.metric == metric)
        .unwrap()
        .value = EvidenceValue::Known {
        decimal: value.into(),
    };
}

#[test]
fn golden_fixture_reproduces_hand_calculation_exactly() {
    let receipt = run(&contract(), &snapshot()).unwrap();
    assert_eq!(decimal(&receipt, OutputMetric::RevenueOrValue), "4500");
    assert_eq!(
        decimal(&receipt, OutputMetric::ActiveHumanCostPerWorkflow),
        "0.3"
    );
    assert_eq!(decimal(&receipt, OutputMetric::VariableCostTotal), "1550");
    assert_eq!(decimal(&receipt, OutputMetric::TotalCost), "2350");
    assert_eq!(
        decimal(&receipt, OutputMetric::CostPerAttemptedWorkflow),
        "1.96"
    );
    assert_eq!(
        decimal(&receipt, OutputMetric::CostPerTerminalWorkflow),
        "2.14"
    );
    assert_eq!(
        decimal(&receipt, OutputMetric::CostPerSuccessfulWorkflow),
        "2.35"
    );
    assert_eq!(
        decimal(&receipt, OutputMetric::ContributionPerWorkflow),
        "2.95"
    );
    assert_eq!(decimal(&receipt, OutputMetric::OperatingSurplus), "2150");
    assert_eq!(
        decimal(&receipt, OutputMetric::GrossMarginRatio),
        "0.477778"
    );
    assert_eq!(decimal(&receipt, OutputMetric::BreakEvenPrice), "2.35");
    assert_eq!(decimal(&receipt, OutputMetric::BreakEvenVolume), "272");
    assert_eq!(decimal(&receipt, OutputMetric::PaybackSeconds), "632624");
    assert!(receipt.outputs.iter().all(|output| {
        !output.explanation.is_empty()
            && output.derivation.input_digest == receipt.input_digest
            && output
                .derivation
                .input_source_ids
                .iter()
                .any(|source| source.starts_with("workflow_evidence_snapshot:sha256:"))
    }));
}

#[test]
fn zero_volume_and_negative_contribution_have_explicit_null_semantics() {
    let mut zero = contract();
    set(&mut zero, Metric::WorkflowVolume, "0");
    let receipt = run(&zero, &snapshot()).unwrap();
    assert_eq!(
        unknown(&receipt, OutputMetric::GrossMarginRatio),
        "zero_denominator"
    );
    assert_eq!(
        unknown(&receipt, OutputMetric::BreakEvenPrice),
        "zero_denominator"
    );
    assert_eq!(
        unknown(&receipt, OutputMetric::PaybackSeconds),
        "zero_volume"
    );

    let mut loss = contract();
    set(&mut loss, Metric::VariableCostPerWorkflow, "5");
    let receipt = run(&loss, &snapshot()).unwrap();
    assert_eq!(
        unknown(&receipt, OutputMetric::BreakEvenVolume),
        "non_positive_contribution"
    );
    assert_eq!(
        unknown(&receipt, OutputMetric::PaybackSeconds),
        "non_positive_contribution"
    );
    assert_eq!(
        decimal(&receipt, OutputMetric::ContributionPerWorkflow),
        "-0.8"
    );
}

#[test]
fn refuses_mixed_currency_partial_attribution_and_tampered_snapshot() {
    let mut mixed = contract();
    mixed
        .inputs
        .iter_mut()
        .find(|item| item.metric == Metric::VariableCostPerWorkflow)
        .unwrap()
        .unit = Unit::Money {
        currency: "EUR".into(),
    };
    assert!(matches!(
        run(&mixed, &snapshot()),
        Err(CalculatorRefusal::Contract {
            refusal: ContractRefusal::MixedCurrency { .. }
        })
    ));

    let mut partial = snapshot();
    partial.quality.exclusions.push(SnapshotExclusion {
        source_kind: "spend_event".into(),
        source_id: Uuid::from_u128(99),
        code: "unresolved_agent_identity".into(),
    });
    partial.quality.unresolved_spend_count = 1;
    refresh(&mut partial);
    assert!(matches!(
        run(&contract(), &partial),
        Err(CalculatorRefusal::IncompleteAttribution { .. })
    ));

    let mut tampered = snapshot();
    tampered.evidence.successful_runs = 999;
    assert_eq!(
        run(&contract(), &tampered),
        Err(CalculatorRefusal::InvalidSnapshotDigest)
    );
}

#[test]
fn credits_require_explicit_kind_and_late_spend_is_refused() {
    let credit = |kind: &str, amount: &str, occurred_at| SpendLineage {
        spend_event_id: Uuid::new_v4(),
        link_id: Uuid::new_v4(),
        task_id: Uuid::new_v4(),
        run_id: Uuid::new_v4(),
        company_agent_id: None,
        kind: kind.into(),
        amount: amount.into(),
        currency: "USD".into(),
        occurred_at,
    };
    let mut allowed = snapshot();
    allowed.evidence.spend = vec![
        credit("model_usage", "20", ts(20)),
        credit("provider_credit", "-5", ts(20)),
    ];
    refresh(&mut allowed);
    assert!(run(&contract(), &allowed).is_ok());

    let mut invalid = snapshot();
    invalid.evidence.spend = vec![credit("model_usage", "-5", ts(20))];
    refresh(&mut invalid);
    assert!(matches!(
        run(&contract(), &invalid),
        Err(CalculatorRefusal::InvalidCredit { .. })
    ));

    let mut late = snapshot();
    late.evidence.spend = vec![credit("model_usage", "5", ts(29) + Duration::seconds(1))];
    refresh(&mut late);
    assert!(matches!(
        run(&contract(), &late),
        Err(CalculatorRefusal::EvidenceAfterAsOf { .. })
    ));
}

#[test]
fn reopened_counts_cannot_inflate_cost_denominators() {
    let baseline = run(&contract(), &snapshot()).unwrap();
    let mut reopened = snapshot();
    reopened.evidence.reopened_generations = 500;
    refresh(&mut reopened);
    let receipt = run(&contract(), &reopened).unwrap();
    assert_eq!(
        decimal(&baseline, OutputMetric::CostPerSuccessfulWorkflow),
        decimal(&receipt, OutputMetric::CostPerSuccessfulWorkflow)
    );
    assert_eq!(
        decimal(&baseline, OutputMetric::CostPerAttemptedWorkflow),
        decimal(&receipt, OutputMetric::CostPerAttemptedWorkflow)
    );
}

#[test]
fn identical_calculator_input_has_identical_output_digest() {
    let contract = contract();
    let snapshot = snapshot();
    let first = calculate(&CalculatorRequest {
        contract: &contract,
        evidence_snapshot: &snapshot,
        scenario_key: "baseline",
        calculated_at: ts(29),
        currency_scale: 2,
    })
    .unwrap();
    let second = calculate(&CalculatorRequest {
        contract: &contract,
        evidence_snapshot: &snapshot,
        scenario_key: "baseline",
        calculated_at: ts(29) + Duration::hours(1),
        currency_scale: 2,
    })
    .unwrap();
    assert_eq!(first.input_digest, second.input_digest);
    assert_eq!(first.output_digest, second.output_digest);
    assert_eq!(first.outputs, second.outputs);
}

#[test]
fn fixed_point_math_has_no_binary_float_drift() {
    let mut exact = contract();
    set(&mut exact, Metric::WorkflowVolume, "3");
    set(&mut exact, Metric::CustomerValuePerWorkflow, "0.3");
    set(&mut exact, Metric::VariableCostPerWorkflow, "0.1");
    set(&mut exact, Metric::FixedCostPerWindow, "0");
    set(&mut exact, Metric::ActiveHumanReviewSecondsPerWorkflow, "0");
    let receipt = run(&exact, &snapshot()).unwrap();
    assert_eq!(decimal(&receipt, OutputMetric::RevenueOrValue), "0.9");
    assert_eq!(decimal(&receipt, OutputMetric::VariableCostTotal), "0.3");
    assert_eq!(decimal(&receipt, OutputMetric::OperatingSurplus), "0.6");
}

#[test]
fn cost_and_realized_value_monotonicity_hold_across_fixtures() {
    let snapshot = snapshot();
    for cost in ["0", "0.5", "1", "2", "4"] {
        let mut lower = contract();
        set(&mut lower, Metric::VariableCostPerWorkflow, cost);
        let mut higher = lower.clone();
        let parsed = FixedDecimal::parse(cost)
            .unwrap()
            .checked_add(FixedDecimal::parse("0.25").unwrap())
            .unwrap()
            .canonical_string();
        set(&mut higher, Metric::VariableCostPerWorkflow, &parsed);
        let lower_receipt = run(&lower, &snapshot).unwrap();
        let higher_receipt = run(&higher, &snapshot).unwrap();
        let lower_contribution = FixedDecimal::parse(decimal(
            &lower_receipt,
            OutputMetric::ContributionPerWorkflow,
        ))
        .unwrap();
        let higher_contribution = FixedDecimal::parse(decimal(
            &higher_receipt,
            OutputMetric::ContributionPerWorkflow,
        ))
        .unwrap();
        assert!(
            higher_contribution
                .checked_sub(lower_contribution)
                .unwrap()
                .coefficient
                <= 0
        );
    }
    for value in ["0", "1", "2", "4", "8"] {
        let mut lower = contract();
        set(&mut lower, Metric::CustomerValuePerWorkflow, value);
        let mut higher = lower.clone();
        let parsed = FixedDecimal::parse(value)
            .unwrap()
            .checked_add(FixedDecimal::parse("0.25").unwrap())
            .unwrap()
            .canonical_string();
        set(&mut higher, Metric::CustomerValuePerWorkflow, &parsed);
        let lower_receipt = run(&lower, &snapshot).unwrap();
        let higher_receipt = run(&higher, &snapshot).unwrap();
        let lower_contribution = FixedDecimal::parse(decimal(
            &lower_receipt,
            OutputMetric::ContributionPerWorkflow,
        ))
        .unwrap();
        let higher_contribution = FixedDecimal::parse(decimal(
            &higher_receipt,
            OutputMetric::ContributionPerWorkflow,
        ))
        .unwrap();
        assert!(
            higher_contribution
                .checked_sub(lower_contribution)
                .unwrap()
                .coefficient
                >= 0
        );
    }
}
