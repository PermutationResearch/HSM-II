//! Inventory decision pilot → Decision Episode adapter.
//!
//! The pilot in `company_os_decision_engine::pilot` produces one
//! [`DecisionRecord`] per period. This module maps a record onto the existing
//! Decision Episode contract so it is stored, replayed, and governed like any
//! other decision: the solver's candidates become the sealed alternatives, the
//! record digest becomes the context digest, the predeclared pilot metrics
//! become the expected outcomes, the executed action becomes the resolution
//! (with a human override intervention when the approver departed from the
//! recommendation), and the realized period becomes an outcome observation
//! compared against the predeclared baseline.
//!
//! Nothing here writes or executes. Callers submit the returned `OpenDecision`
//! and commands through the authenticated episode HTTP adapter, whose actor
//! checks still apply (a human intervention must be posted by its actor).

use chrono::{DateTime, Utc};
use company_os_decision_engine::pilot::{
    metric_definitions, ArmPeriod, Better, DecisionRecord, DEFINITIONS_VERSION,
};
use company_os_decision_engine::{input_digest, ENGINE_VERSION};
use uuid::Uuid;

use crate::decision_episode::{
    DecisionAlternative, DecisionCommand, DecisionEpisodeDocumentV1, DecisionEvent, DecisionMode,
    DecisionResolution, ExpectedOutcome, HumanIntervention, InterventionKind,
    InterventionReasonCode, OpenDecision, OutcomeComparison, OutcomeDirection, OutcomeMeasure,
    OutcomeObservation, OutcomeStatus, OutcomeValue, ProvenanceClass, Recommendation,
};

/// The alternative an approver selects when the executed quantity differs
/// from every candidate the solver evaluated.
pub const OPERATOR_OVERRIDE_OPTION: &str = "operator_set_quantity";
/// The predeclared baseline policy as a sealed alternative.
pub const BASELINE_OPTION: &str = "predeclared_baseline";

/// Identity and timing the episode store needs; the pilot record does not
/// know which company, task, or DRI it belongs to.
#[derive(Clone, Debug, PartialEq)]
pub struct EpisodeBinding {
    pub episode_id: Uuid,
    pub company_id: Uuid,
    pub task_id: Option<Uuid>,
    pub goal_id: Option<Uuid>,
    pub dri_ref: String,
    pub opened_by: String,
    pub opened_at: DateTime<Utc>,
    /// End of the period the decision covers; outcomes before it are
    /// preliminary.
    pub outcome_horizon_at: DateTime<Utc>,
}

/// Stable, idempotent episode key: one episode per pilot period.
pub fn decision_key(record: &DecisionRecord) -> String {
    format!(
        "inventory_pilot:{}:period:{}",
        record.pilot_ref, record.period
    )
}

pub fn open_decision(
    record: &DecisionRecord,
    binding: &EpisodeBinding,
) -> Result<OpenDecision, String> {
    let item = assumption_text(record, "item").unwrap_or_else(|| "the item".into());
    let mut alternatives: Vec<DecisionAlternative> = record
        .proof
        .candidates
        .iter()
        .map(|candidate| DecisionAlternative {
            key: candidate.label.clone(),
            label: format!(
                "Order up to {} ({})",
                candidate.order_up_to, candidate.label
            ),
        })
        .collect();
    let adopted = &record.proof.decision;
    if !alternatives
        .iter()
        .any(|option| option.key == adopted.candidate_label)
    {
        // The capacity cap produces a level no grid candidate had.
        alternatives.push(DecisionAlternative {
            key: adopted.candidate_label.clone(),
            label: format!(
                "Order up to {} ({})",
                adopted.order_up_to, adopted.candidate_label
            ),
        });
    }
    alternatives.push(DecisionAlternative {
        key: BASELINE_OPTION.into(),
        label: format!(
            "Predeclared baseline: order {} now",
            record.baseline_order_quantity
        ),
    });
    alternatives.push(DecisionAlternative {
        key: OPERATOR_OVERRIDE_OPTION.into(),
        label: "Operator-set order quantity, recorded in the action evidence".into(),
    });

    let expected_outcomes = metric_definitions()
        .into_iter()
        .flat_map(|definition| {
            let direction = match definition.better {
                Better::Higher => OutcomeDirection::Increase,
                Better::Lower => OutcomeDirection::Decrease,
            };
            let mut outcomes = vec![ExpectedOutcome {
                metric: definition.metric.clone(),
                direction,
                target: None,
                evaluation_note: format!("{} ({DEFINITIONS_VERSION})", definition.definition),
            }];
            if definition.compared {
                outcomes.push(ExpectedOutcome {
                    metric: baseline_metric(&definition.metric),
                    direction: OutcomeDirection::Observe,
                    target: None,
                    evaluation_note: format!(
                        "Counterfactual: the predeclared baseline replayed on the same realized demand. {}",
                        definition.definition
                    ),
                });
            }
            outcomes
        })
        .collect();

    Ok(OpenDecision {
        episode_id: binding.episode_id,
        company_id: binding.company_id,
        task_id: binding.task_id,
        goal_id: binding.goal_id,
        dri_ref: binding.dri_ref.clone(),
        opened_by: binding.opened_by.clone(),
        question: format!(
            "How much of {item} should be ordered in period {} of pilot {}?",
            record.period, record.pilot_ref
        ),
        objective: "Minimize shortage plus holding cost against the predeclared baseline without lowering service level.".into(),
        expected_outcomes,
        alternatives,
        context_digest: record.decision_digest.clone(),
        policy_version: ENGINE_VERSION.into(),
        policy_digest: input_digest(&(ENGINE_VERSION, DEFINITIONS_VERSION))?,
        outcome_horizon_at: binding.outcome_horizon_at,
        opened_at: binding.opened_at,
    })
}

/// The solver's recommendation. `confidence` is the forecast's observed 80 %
/// interval coverage so far, and 0 before any observation: the engine has no
/// calibrated probability of being right, and this says how well its
/// forecasts have held up, nothing more.
pub fn recommendation(record: &DecisionRecord, recommended_at: DateTime<Utc>) -> Recommendation {
    let decision = &record.proof.decision;
    let confidence = record
        .proof
        .calibration
        .as_ref()
        .and_then(|calibration| calibration.coverage_80)
        .unwrap_or(0.0)
        .clamp(0.0, 1.0);
    Recommendation {
        option_key: decision.candidate_label.clone(),
        rationale: format!(
            "{} Order {} now to reach {}.",
            decision.rationale, decision.order_quantity_now, decision.order_up_to
        ),
        confidence,
        evidence_refs: vec![
            format!("decision_proof:{}", record.proof.input_digest),
            format!("inventory_pilot_record:{}", record.decision_digest),
            format!("source_snapshot:{}", record.source_snapshot.content_digest),
        ],
        recommended_at,
        model_provenance: None,
    }
}

/// The resolution, preceded by an override intervention when the executed
/// quantity departed from the recommendation. A decision that followed the
/// recommendation resolves as automated, with the approval as its authority.
pub fn resolution_commands(
    record: &DecisionRecord,
    decided_at: DateTime<Utc>,
) -> Result<Vec<DecisionCommand>, String> {
    let action = record
        .action
        .as_ref()
        .ok_or("the record has no action evidence to resolve with")?;
    let authority_ref = action
        .approval_ref
        .clone()
        .unwrap_or_else(|| format!("no_order_executed:{}", record.decision_digest));
    if !action.overridden {
        return Ok(vec![DecisionCommand::Resolve(DecisionResolution {
            option_key: record.proof.decision.candidate_label.clone(),
            mode: DecisionMode::Automated,
            decided_by: action.actor_ref.clone(),
            authority_ref,
            decided_at,
        })]);
    }
    let mut evidence_refs = vec![format!("inventory_pilot_record:{}", record.decision_digest)];
    evidence_refs.extend(action.action_ref.iter().cloned());
    Ok(vec![
        DecisionCommand::RecordHumanIntervention(HumanIntervention {
            kind: InterventionKind::Override,
            selected_option_key: Some(OPERATOR_OVERRIDE_OPTION.into()),
            actor_ref: action.actor_ref.clone(),
            rationale: format!(
                "Executed {} instead of the recommended {}: {}",
                action.executed_order_quantity,
                action.recommended_order_quantity,
                action.override_reason.clone().unwrap_or_default()
            ),
            reason_codes: vec![InterventionReasonCode::Other],
            missing_context: Vec::new(),
            evidence_refs,
            intervened_at: decided_at,
        }),
        DecisionCommand::Resolve(DecisionResolution {
            option_key: OPERATOR_OVERRIDE_OPTION.into(),
            mode: DecisionMode::Human,
            decided_by: action.actor_ref.clone(),
            authority_ref,
            decided_at,
        }),
    ])
}

/// The realized period, measured for the engine arm as operated and for the
/// predeclared baseline replayed on the same demand.
pub fn outcome_command(
    record: &DecisionRecord,
    observation_id: Uuid,
    status: OutcomeStatus,
    observed_at: DateTime<Utc>,
    as_of: DateTime<Utc>,
) -> Result<DecisionCommand, String> {
    let outcome = record
        .outcome
        .as_ref()
        .ok_or("the record has no realized outcome yet")?;
    let currency = assumption_text(record, "currency");
    let action = record.action.as_ref();
    let override_value = action.map(|action| if action.overridden { 1.0 } else { 0.0 });
    let mut measures = arm_measures(
        &outcome.engine,
        outcome.realized_demand,
        "",
        &currency,
        ProvenanceClass::Derived,
    );
    measures.extend(arm_measures(
        &outcome.baseline,
        outcome.realized_demand,
        "baseline_",
        &currency,
        ProvenanceClass::Estimated,
    ));
    measures.push(OutcomeMeasure {
        metric: "override_rate".into(),
        value: match override_value {
            Some(value) => known(value, "ratio", None, ProvenanceClass::Observed),
            None => OutcomeValue::Unknown {
                reason: crate::decision_episode::OutcomeUnknownReason::NotObserved,
            },
        },
    });
    Ok(DecisionCommand::ObserveOutcome(OutcomeObservation {
        observation_id,
        status,
        summary: format!(
            "Period {}: demand {}, engine arm short {} units, baseline short {} units.",
            record.period,
            outcome.realized_demand,
            outcome.engine.shortage_units,
            outcome.baseline.shortage_units
        ),
        measures,
        comparison: OutcomeComparison::Baseline {
            baseline_ref: format!("inventory_pilot_baseline:{}", record.setup_digest),
        },
        evidence_refs: vec![
            format!("inventory_pilot_record:{}", record.decision_digest),
            format!("source_snapshot:{}", record.source_snapshot.content_digest),
        ],
        observed_at,
        as_of,
    }))
}

/// Timing for a closed record replayed as a whole episode document.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EpisodeTimeline {
    pub recommended_at: DateTime<Utc>,
    pub decided_at: DateTime<Utc>,
    pub observation_id: Uuid,
    pub observed_at: DateTime<Utc>,
    pub as_of: DateTime<Utc>,
    pub status: OutcomeStatus,
}

/// A closed record as a complete, replay-validated episode document: open,
/// recommendation, resolution, and outcome, checked by the same domain rules
/// the live HTTP path applies.
pub fn episode_document(
    record: &DecisionRecord,
    binding: &EpisodeBinding,
    timeline: &EpisodeTimeline,
) -> Result<DecisionEpisodeDocumentV1, String> {
    let open = open_decision(record, binding)?;
    let mut events = vec![DecisionEvent::RecommendationRecorded(recommendation(
        record,
        timeline.recommended_at,
    ))];
    for command in resolution_commands(record, timeline.decided_at)? {
        events.push(match command {
            DecisionCommand::RecordHumanIntervention(value) => {
                DecisionEvent::HumanInterventionRecorded(value)
            }
            DecisionCommand::Resolve(value) => DecisionEvent::DecisionResolved(value),
            _ => return Err("unexpected resolution command".into()),
        });
    }
    if let DecisionCommand::ObserveOutcome(observation) = outcome_command(
        record,
        timeline.observation_id,
        timeline.status,
        timeline.observed_at,
        timeline.as_of,
    )? {
        events.push(DecisionEvent::OutcomeObserved(observation));
    }
    DecisionEpisodeDocumentV1::try_new(open, events)
        .map_err(|error| format!("episode rejected: {} ({})", error.code, error.field))
}

fn baseline_metric(metric: &str) -> String {
    format!("baseline_{metric}")
}

/// Per-period values for the metrics the pilot compares. Sums over periods
/// (fill rate over total demand, shortage-free share of periods) are the
/// scorecard's job; one episode reports its own period.
fn arm_measures(
    arm: &ArmPeriod,
    demand: f64,
    prefix: &str,
    currency: &Option<String>,
    provenance: ProvenanceClass,
) -> Vec<OutcomeMeasure> {
    let fill_rate = if demand > 0.0 {
        arm.served_units / demand
    } else {
        1.0
    };
    let cycle = if arm.shortage_units > 0.0 { 0.0 } else { 1.0 };
    let money = |value: f64| known(value, "currency", currency.clone(), provenance);
    vec![
        measure(
            prefix,
            "fill_rate",
            known(fill_rate, "ratio", None, provenance),
        ),
        measure(
            prefix,
            "cycle_service_level",
            known(cycle, "ratio", None, provenance),
        ),
        measure(prefix, "shortage_cost", money(arm.shortage_cost)),
        measure(prefix, "holding_cost", money(arm.holding_cost)),
        measure(
            prefix,
            "total_cost",
            money(arm.shortage_cost + arm.holding_cost),
        ),
        measure(
            prefix,
            "average_working_capital",
            money(arm.working_capital),
        ),
    ]
}

fn measure(prefix: &str, metric: &str, value: OutcomeValue) -> OutcomeMeasure {
    OutcomeMeasure {
        metric: format!("{prefix}{metric}"),
        value,
    }
}

fn known(
    value: f64,
    unit: &str,
    currency: Option<String>,
    provenance: ProvenanceClass,
) -> OutcomeValue {
    OutcomeValue::Known {
        canonical_value: format!("{:.4}", value),
        unit: unit.into(),
        currency,
        provenance,
    }
}

fn assumption_text(record: &DecisionRecord, key: &str) -> Option<String> {
    record
        .proof
        .assumptions
        .iter()
        .find(|assumption| assumption.key == key)
        .and_then(|assumption| assumption.value.as_str().map(str::to_owned))
}
