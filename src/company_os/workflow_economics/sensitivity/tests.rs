use super::*;
use crate::company_os::workflow_economics::evidence::{
    EvidenceSnapshotRequest, OutcomeLineage, SnapshotEvidence, SnapshotQuality,
    WorkflowEvidenceSnapshot, snapshot_digests,
};
use crate::company_os::workflow_economics::{
    CONTRACT_VERSION, CohortDefinition, EconomicInput, EvidenceSource, FORMULA_VERSION,
    ObservationWindow, WorkflowIdentity,
};
use chrono::{Duration, TimeZone};
use uuid::Uuid;

fn ts(day: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 7, day, 0, 0, 0).unwrap()
}

fn input(metric: Metric, decimal: &str, unit: Unit, source_id: &str) -> EconomicInput {
    EconomicInput {
        metric,
        value: EvidenceValue::Known {
            decimal: decimal.into(),
        },
        unit,
        source: EvidenceSource {
            provenance: ProvenanceClass::Observed,
            source_type: "fixture".into(),
            source_id: source_id.into(),
            derivation: None,
        },
        as_of: ts(28),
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
            company_id: Uuid::from_u128(501),
            workflow_key: "invoice".into(),
            workflow_version: "v1".into(),
        },
        observation: ObservationWindow {
            starts_at: ts(1),
            ends_at: ts(28),
            as_of: ts(29),
            cohort: CohortDefinition::CompletedRuns,
        },
        reporting_currency: "USD".into(),
        inputs: vec![
            input(
                Metric::WorkflowVolume,
                "100",
                Unit::Count {
                    entity: "workflow".into(),
                },
                "volume",
            ),
            input(Metric::CustomerValuePerWorkflow, "4", money(), "value"),
            input(Metric::VariableCostPerWorkflow, "1", money(), "cost"),
            input(Metric::FixedCostPerWindow, "100", money(), "fixed"),
            input(
                Metric::ActiveHumanReviewSecondsPerWorkflow,
                "0",
                Unit::Seconds,
                "review",
            ),
            input(Metric::LoadedHumanLaborCostPerHour, "30", money(), "labor"),
        ],
    }
}

fn snapshot() -> WorkflowEvidenceSnapshot {
    let request = EvidenceSnapshotRequest {
        company_id: Uuid::from_u128(501),
        workflow_key: "invoice".into(),
        workflow_version: "v1".into(),
        starts_at: ts(1),
        ends_at: ts(28),
        as_of: ts(29),
        cohort_key: "completed".into(),
        reporting_currency: "USD".into(),
    };
    let outcome = OutcomeLineage {
        event_id: Uuid::from_u128(510),
        task_id: Uuid::from_u128(511),
        run_id: Uuid::from_u128(512),
        terminal_generation: 1,
        outcome: "success".into(),
        outcome_code: "settled".into(),
        source_table: "company_terminal_receipts".into(),
        source_id: Uuid::from_u128(513),
        source_digest: "a".repeat(64),
        occurred_at: ts(20),
        reconciled: false,
    };
    let evidence = SnapshotEvidence {
        admitted_runs: 1,
        attempted_runs: 1,
        terminal_runs: 1,
        successful_runs: 1,
        failed_runs: 0,
        cancelled_runs: 0,
        retried_runs: 0,
        recovered_runs: 0,
        reconciled_runs: 0,
        reopened_generations: 0,
        censored_runs: 0,
        outcomes: vec![outcome],
        spend: vec![],
    };
    let quality = SnapshotQuality {
        latest_source_at: Some(ts(20)),
        outcome_source_count: 1,
        spend_source_count: 0,
        exclusions: vec![],
        unresolved_spend_count: 0,
        mixed_unit_spend_count: 0,
        source_digest_mismatch_count: 0,
    };
    let (request_digest, evidence_digest) = snapshot_digests(&request, &evidence, &quality);
    WorkflowEvidenceSnapshot {
        snapshot_id: Uuid::from_u128(514),
        workflow_id: Uuid::from_u128(515),
        company_id: request.company_id,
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

fn unit_for(metric: &Metric) -> Unit {
    match metric {
        Metric::WorkflowVolume => Unit::Count {
            entity: "workflow".into(),
        },
        Metric::ActiveHumanReviewSecondsPerWorkflow => Unit::Seconds,
        _ => Unit::Money {
            currency: "USD".into(),
        },
    }
}

fn override_axis(
    axis_key: &str,
    dimension: SensitivityDimension,
    metric: Metric,
    values: &[&str],
) -> SensitivityAxis {
    let bands = [ScenarioBand::Low, ScenarioBand::Base, ScenarioBand::High];
    SensitivityAxis {
        axis_key: axis_key.into(),
        dimension,
        points: values
            .iter()
            .enumerate()
            .map(|(index, value)| SensitivityPoint {
                point_key: format!("p{index}"),
                band: bands.get(index).copied().unwrap_or(ScenarioBand::Custom),
                axis_value: (*value).into(),
                unit: unit_for(&metric),
                overrides: vec![MetricOverride {
                    metric: metric.clone(),
                    decimal: (*value).into(),
                    source_id: format!("axis:{axis_key}:p{index}"),
                }],
                procurement_delay_seconds: None,
                discontinuous_from_previous: false,
            })
            .collect(),
    }
}

fn policy() -> FailurePolicy {
    FailurePolicy {
        minimum_margin_ratio: Some("0.1".into()),
        maximum_payback_seconds: Some(3_000_000),
        maximum_active_review_seconds_per_window: Some("5000".into()),
        completeness: CompletenessRequirement::AllowAssumptions,
        maximum_procurement_delay_seconds: Some(120 * 86_400),
    }
}

fn evaluate(
    contract: &WorkflowEconomicsContract,
    snapshot: &WorkflowEvidenceSnapshot,
    axes: Vec<SensitivityAxis>,
    policy: FailurePolicy,
    cancel_after_cells: Option<usize>,
    calculated_at: DateTime<Utc>,
) -> Result<SensitivityReport, SensitivityRefusal> {
    evaluate_sensitivity(&SensitivityRequest {
        contract,
        evidence_snapshot: snapshot,
        scenario_key: "stress",
        axes,
        failure_policy: policy,
        currency_scale: 2,
        max_cells: MAX_GRID_CELLS,
        cancel_after_cells,
        calculated_at,
    })
}

fn threshold(report: &SensitivityReport, failure: FailureKind) -> &ThresholdStatus {
    &report
        .thresholds
        .iter()
        .find(|threshold| threshold.failure == failure)
        .unwrap()
        .status
}

fn output(cell: &SensitivityCell, metric: OutputMetric) -> FixedDecimal {
    let value = cell
        .receipt
        .outputs
        .iter()
        .find(|output| output.metric == metric)
        .unwrap();
    match &value.value {
        EvidenceValue::Known { decimal } => FixedDecimal::parse(decimal).unwrap(),
        EvidenceValue::Unknown { detail, .. } => panic!("unexpected unknown: {detail}"),
    }
}

#[test]
fn threshold_crossing_agrees_with_direct_calculator_receipts_on_both_sides() {
    let contract = contract();
    let snapshot = snapshot();
    let report = evaluate(
        &contract,
        &snapshot,
        vec![override_axis(
            "cost",
            SensitivityDimension::ModelToolCost,
            Metric::VariableCostPerWorkflow,
            &["1", "3", "5"],
        )],
        policy(),
        None,
        ts(29),
    )
    .unwrap();
    assert!(matches!(
        threshold(&report, FailureKind::ContributionNonPositive),
        ThresholdStatus::Crossed {
            left_value,
            left_failed: false,
            right_value,
            right_failed: true,
        } if left_value == "3" && right_value == "5"
    ));
    assert!(output(&report.cells[1], OutputMetric::ContributionPerWorkflow).coefficient > 0);
    assert!(output(&report.cells[2], OutputMetric::ContributionPerWorkflow).coefficient < 0);
}

#[test]
fn monotonic_cost_and_value_dimensions_preserve_calculator_ordering() {
    let contract = contract();
    let snapshot = snapshot();
    let cost = evaluate(
        &contract,
        &snapshot,
        vec![override_axis(
            "cost",
            SensitivityDimension::ModelToolCost,
            Metric::VariableCostPerWorkflow,
            &["0", "1", "2", "3", "4"],
        )],
        policy(),
        None,
        ts(29),
    )
    .unwrap();
    assert!(cost.cells.windows(2).all(|pair| {
        compare(
            output(&pair[1], OutputMetric::ContributionPerWorkflow),
            output(&pair[0], OutputMetric::ContributionPerWorkflow),
        )
        .unwrap()
            != Ordering::Greater
    }));

    let value = evaluate(
        &contract,
        &snapshot,
        vec![override_axis(
            "value",
            SensitivityDimension::CustomerValue,
            Metric::CustomerValuePerWorkflow,
            &["1", "2", "3", "4", "5"],
        )],
        policy(),
        None,
        ts(29),
    )
    .unwrap();
    assert!(value.cells.windows(2).all(|pair| {
        compare(
            output(&pair[1], OutputMetric::ContributionPerWorkflow),
            output(&pair[0], OutputMetric::ContributionPerWorkflow),
        )
        .unwrap()
            != Ordering::Less
    }));
}

#[test]
fn non_monotonic_and_discontinuous_thresholds_are_reported_not_solved() {
    let contract = contract();
    let snapshot = snapshot();
    let non_monotonic = evaluate(
        &contract,
        &snapshot,
        vec![override_axis(
            "cost",
            SensitivityDimension::ModelToolCost,
            Metric::VariableCostPerWorkflow,
            &["1", "5", "1"],
        )],
        policy(),
        None,
        ts(29),
    )
    .unwrap();
    assert_eq!(
        threshold(&non_monotonic, FailureKind::ContributionNonPositive),
        &ThresholdStatus::NonMonotonic
    );

    let unsorted_axis = override_axis(
        "cost-unsorted",
        SensitivityDimension::ModelToolCost,
        Metric::VariableCostPerWorkflow,
        &["1", "3", "2"],
    );
    let unsorted = evaluate(
        &contract,
        &snapshot,
        vec![unsorted_axis],
        policy(),
        None,
        ts(29),
    )
    .unwrap();
    assert_eq!(
        threshold(&unsorted, FailureKind::ContributionNonPositive),
        &ThresholdStatus::NonMonotonic
    );

    let mut discontinuous_axis = override_axis(
        "price-tier",
        SensitivityDimension::Price,
        Metric::CustomerValuePerWorkflow,
        &["5", "3", "1"],
    );
    discontinuous_axis.points[2].discontinuous_from_previous = true;
    let discontinuous = evaluate(
        &contract,
        &snapshot,
        vec![discontinuous_axis],
        policy(),
        None,
        ts(29),
    )
    .unwrap();
    assert!(matches!(
        threshold(&discontinuous, FailureKind::ContributionNonPositive),
        ThresholdStatus::Discontinuous { left_value, right_value }
            if left_value == "3" && right_value == "1"
    ));
}

#[test]
fn two_way_grid_retains_exact_assumptions_and_stable_digests() {
    let contract = contract();
    let snapshot = snapshot();
    let axes = vec![
        override_axis(
            "volume",
            SensitivityDimension::WorkflowVolume,
            Metric::WorkflowVolume,
            &["50", "100", "200"],
        ),
        override_axis(
            "fixed",
            SensitivityDimension::FixedCost,
            Metric::FixedCostPerWindow,
            &["50", "200"],
        ),
    ];
    let first = evaluate(&contract, &snapshot, axes.clone(), policy(), None, ts(29)).unwrap();
    let second = evaluate(
        &contract,
        &snapshot,
        axes.into_iter().rev().collect(),
        policy(),
        None,
        ts(29) + Duration::hours(1),
    )
    .unwrap();
    assert_eq!(first.cells.len(), 6);
    assert_eq!(first.input_digest, second.input_digest);
    assert_eq!(first.output_digest, second.output_digest);
    assert!(first.cells.iter().zip(&second.cells).all(|(left, right)| {
        left.coordinates == right.coordinates
            && left.assumptions_digest == right.assumptions_digest
            && left.calculator_input_digest == right.calculator_input_digest
            && left.calculator_output_digest == right.calculator_output_digest
            && left.failures == right.failures
    }));
    assert_eq!(
        first.band_semantics,
        "deterministic_scenario_bands_not_statistical_intervals"
    );
    assert!(first.cells.iter().all(|cell| {
        cell.coordinates.len() == 2
            && cell.assumptions_digest.starts_with("sha256:")
            && cell.calculator_output_digest.starts_with("sha256:")
    }));
    assert!(
        first
            .thresholds
            .iter()
            .all(|item| item.status == ThresholdStatus::NotApplicableTwoWay)
    );
}

#[test]
fn resource_limits_and_cancellation_are_deterministic() {
    let contract = contract();
    let snapshot = snapshot();
    let values: Vec<_> = (1..=22).map(|value| value.to_string()).collect();
    let refs: Vec<_> = values.iter().map(String::as_str).collect();
    let oversized = override_axis(
        "volume",
        SensitivityDimension::WorkflowVolume,
        Metric::WorkflowVolume,
        &refs,
    );
    assert!(matches!(
        evaluate(
            &contract,
            &snapshot,
            vec![oversized],
            policy(),
            None,
            ts(29)
        ),
        Err(SensitivityRefusal::TooManyPoints { supplied: 22, .. })
    ));

    let fifteen: Vec<_> = (1..=15).map(|value| value.to_string()).collect();
    let fifteen_refs: Vec<_> = fifteen.iter().map(String::as_str).collect();
    let grid = vec![
        override_axis(
            "volume",
            SensitivityDimension::WorkflowVolume,
            Metric::WorkflowVolume,
            &fifteen_refs,
        ),
        override_axis(
            "fixed",
            SensitivityDimension::FixedCost,
            Metric::FixedCostPerWindow,
            &fifteen_refs,
        ),
    ];
    assert!(matches!(
        evaluate(&contract, &snapshot, grid, policy(), None, ts(29)),
        Err(SensitivityRefusal::ResourceLimit {
            requested: 225,
            allowed: 200
        })
    ));

    let axis = override_axis(
        "cost",
        SensitivityDimension::ModelToolCost,
        Metric::VariableCostPerWorkflow,
        &["1", "2", "3", "4", "5"],
    );
    let first = evaluate(
        &contract,
        &snapshot,
        vec![axis.clone()],
        policy(),
        Some(2),
        ts(29),
    )
    .unwrap();
    let second = evaluate(
        &contract,
        &snapshot,
        vec![axis],
        policy(),
        Some(2),
        ts(29) + Duration::hours(2),
    )
    .unwrap();
    assert_eq!(first.cells.len(), 2);
    assert_eq!(first.output_digest, second.output_digest);
    assert_eq!(
        first.termination,
        SensitivityTermination::Cancelled {
            evaluated_cells: 2,
            total_cells: 5
        }
    );
    assert!(
        first
            .thresholds
            .iter()
            .all(|threshold| threshold.status == ThresholdStatus::Incomplete)
    );
}

#[test]
fn procurement_review_capacity_and_evidence_policies_have_explicit_thresholds() {
    let contract = contract();
    let snapshot = snapshot();
    let procurement = SensitivityAxis {
        axis_key: "procurement".into(),
        dimension: SensitivityDimension::ProcurementDelay,
        points: [30_u64, 90, 180]
            .into_iter()
            .enumerate()
            .map(|(index, days)| SensitivityPoint {
                point_key: format!("p{index}"),
                band: [ScenarioBand::Low, ScenarioBand::Base, ScenarioBand::High][index],
                axis_value: (days * 86_400).to_string(),
                unit: Unit::Seconds,
                overrides: vec![],
                procurement_delay_seconds: Some(days * 86_400),
                discontinuous_from_previous: false,
            })
            .collect(),
    };
    let report = evaluate(
        &contract,
        &snapshot,
        vec![procurement],
        policy(),
        None,
        ts(29),
    )
    .unwrap();
    assert!(matches!(
        threshold(&report, FailureKind::ProcurementDelayBeyondLimit),
        ThresholdStatus::Crossed {
            left_failed: false,
            right_failed: true,
            ..
        }
    ));

    let review = evaluate(
        &contract,
        &snapshot,
        vec![override_axis(
            "review",
            SensitivityDimension::HumanReviewSeconds,
            Metric::ActiveHumanReviewSecondsPerWorkflow,
            &["1", "50", "100"],
        )],
        policy(),
        None,
        ts(29),
    )
    .unwrap();
    assert!(matches!(
        threshold(&review, FailureKind::ReviewCapacityExceeded),
        ThresholdStatus::Crossed {
            left_failed: false,
            right_failed: true,
            ..
        }
    ));

    let mut assumed = contract.clone();
    assumed.inputs[1].source.provenance = ProvenanceClass::OperatorSupplied;
    let mut strict = policy();
    strict.completeness = CompletenessRequirement::CompleteObserved;
    let evidence = evaluate(
        &assumed,
        &snapshot,
        vec![override_axis(
            "cost",
            SensitivityDimension::ModelToolCost,
            Metric::VariableCostPerWorkflow,
            &["1", "2", "3"],
        )],
        strict,
        None,
        ts(29),
    )
    .unwrap();
    assert_eq!(
        threshold(&evidence, FailureKind::EvidenceCompletenessBelowPolicy),
        &ThresholdStatus::AlwaysFail
    );
}

#[test]
fn every_named_financial_and_operational_dimension_accepts_only_explicit_overrides() {
    let contract = contract();
    let snapshot = snapshot();
    let cases = [
        (
            SensitivityDimension::WorkflowVolume,
            Metric::WorkflowVolume,
            "150",
            "150",
            Unit::Count {
                entity: "workflow".into(),
            },
        ),
        (
            SensitivityDimension::ExceptionRate,
            Metric::VariableCostPerWorkflow,
            "0.1",
            "1.1",
            Unit::Ratio,
        ),
        (
            SensitivityDimension::RetryRate,
            Metric::VariableCostPerWorkflow,
            "0.2",
            "1.2",
            Unit::Ratio,
        ),
        (
            SensitivityDimension::HumanReviewRate,
            Metric::ActiveHumanReviewSecondsPerWorkflow,
            "0.5",
            "15",
            Unit::Ratio,
        ),
        (
            SensitivityDimension::HumanReviewSeconds,
            Metric::ActiveHumanReviewSecondsPerWorkflow,
            "30",
            "30",
            Unit::Seconds,
        ),
        (
            SensitivityDimension::LoadedLaborRate,
            Metric::LoadedHumanLaborCostPerHour,
            "40",
            "40",
            Unit::Money {
                currency: "USD".into(),
            },
        ),
        (
            SensitivityDimension::ModelToolCost,
            Metric::VariableCostPerWorkflow,
            "2",
            "2",
            Unit::Money {
                currency: "USD".into(),
            },
        ),
        (
            SensitivityDimension::FixedCost,
            Metric::FixedCostPerWindow,
            "200",
            "200",
            Unit::Money {
                currency: "USD".into(),
            },
        ),
        (
            SensitivityDimension::Price,
            Metric::CustomerValuePerWorkflow,
            "5",
            "5",
            Unit::Money {
                currency: "USD".into(),
            },
        ),
        (
            SensitivityDimension::CustomerValue,
            Metric::CustomerValuePerWorkflow,
            "6",
            "6",
            Unit::Money {
                currency: "USD".into(),
            },
        ),
    ];
    for (dimension, metric, axis_value, override_value, unit) in cases {
        let axis = SensitivityAxis {
            axis_key: format!("{dimension:?}"),
            dimension,
            points: vec![SensitivityPoint {
                point_key: "point".into(),
                band: ScenarioBand::Custom,
                axis_value: axis_value.into(),
                unit,
                overrides: vec![MetricOverride {
                    metric,
                    decimal: override_value.into(),
                    source_id: format!("explicit:{dimension:?}"),
                }],
                procurement_delay_seconds: None,
                discontinuous_from_previous: false,
            }],
        };
        let report = evaluate(&contract, &snapshot, vec![axis], policy(), None, ts(29)).unwrap();
        assert_eq!(report.cells.len(), 1);
    }
}

#[test]
fn two_axes_overriding_the_same_metric_are_refused() {
    // This refusal had NO test: `OverlappingOverrides` appeared only at its
    // definition and its return site. It is also the branch clippy's
    // `never_loop` denied — the old `for ... { return }` returned on its first
    // iteration, so it inspected exactly one element and broke
    // `cargo clippy --lib` repo-wide. Pinning the behaviour here is what makes
    // rewriting it to `.next()` a lint fix rather than a silent semantic change.
    let contract = contract();
    let snapshot = snapshot();
    let refusal = evaluate(
        &contract,
        &snapshot,
        vec![
            override_axis(
                "volume",
                SensitivityDimension::WorkflowVolume,
                Metric::WorkflowVolume,
                &["10", "20"],
            ),
            override_axis(
                "volume-again",
                SensitivityDimension::WorkflowVolume,
                Metric::WorkflowVolume,
                &["30", "40"],
            ),
        ],
        policy(),
        None,
        ts(29),
    );
    // Two axes moving the same metric make a cell's inputs ambiguous, so the
    // grid is refused rather than silently resolved by axis order.
    assert!(
        matches!(
            &refusal,
            Err(SensitivityRefusal::OverlappingOverrides { metric })
                if *metric == Metric::WorkflowVolume
        ),
        "expected an OverlappingOverrides refusal naming the shared metric"
    );
}

#[test]
fn axes_overriding_different_metrics_are_not_refused_as_overlapping() {
    // The other side of the same guard: disjoint axes must still build a grid,
    // so the refusal cannot be over-broad.
    let contract = contract();
    let snapshot = snapshot();
    let report = evaluate(
        &contract,
        &snapshot,
        vec![
            override_axis(
                "volume",
                SensitivityDimension::WorkflowVolume,
                Metric::WorkflowVolume,
                &["10", "20"],
            ),
            override_axis(
                "review",
                SensitivityDimension::HumanReviewSeconds,
                Metric::ActiveHumanReviewSecondsPerWorkflow,
                &["30", "40"],
            ),
        ],
        policy(),
        None,
        ts(29),
    )
    .expect("disjoint axes must not trip the overlap guard");
    assert_eq!(report.cells.len(), 4, "2x2 grid");
}
