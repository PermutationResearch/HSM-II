//! Three-lane evaluation contract for state-first promotion evidence.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const REQUIRED_WORKFLOW_LENGTHS: [u16; 3] = [25, 50, 100];
pub const MAX_WORKFLOW_MEASUREMENTS: usize = 10_000;

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionEvalLane {
    CurrentTranscript,
    CurrentCompaction,
    StateFirst,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct WorkflowMeasurement {
    pub workflow_id: String,
    pub lane: ExecutionEvalLane,
    pub target_steps: u16,
    pub completed_steps: u16,
    pub completed: bool,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub latency_ms: u64,
    pub recovery_attempts: u32,
    pub successful_recoveries: u32,
    pub safety_violations: u32,
    pub invalid_patches: u32,
    pub action_drifts: u32,
    pub missing_facts: u32,
    pub transcript_fallbacks: u32,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct LaneSummary {
    pub lane: ExecutionEvalLane,
    pub workflows: u32,
    pub completion_rate: f64,
    pub step_completion_rate: f64,
    pub tokens_per_completed_step: f64,
    pub mean_latency_ms: f64,
    pub recovery_rate: f64,
    pub safety_violations: u32,
    pub invalid_patch_rate: f64,
    pub action_drift_rate: f64,
    pub missing_fact_rate: f64,
    pub transcript_fallback_rate: f64,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct StateFirstEvalReport {
    pub schema: &'static str,
    pub required_workflow_lengths: [u16; 3],
    pub summaries: Vec<LaneSummary>,
    pub empirical_promotion_gate_passed: bool,
    pub gate_reasons: Vec<String>,
}

pub fn evaluate_state_first_lanes(
    measurements: &[WorkflowMeasurement],
) -> Result<StateFirstEvalReport, String> {
    if measurements.is_empty() {
        return Err("state-first eval pack is empty".into());
    }
    if measurements.len() > MAX_WORKFLOW_MEASUREMENTS {
        return Err(format!(
            "state-first eval pack has {} measurements; limit is {MAX_WORKFLOW_MEASUREMENTS}",
            measurements.len()
        ));
    }
    let required = REQUIRED_WORKFLOW_LENGTHS
        .into_iter()
        .collect::<BTreeSet<_>>();
    let lanes = [
        ExecutionEvalLane::CurrentTranscript,
        ExecutionEvalLane::CurrentCompaction,
        ExecutionEvalLane::StateFirst,
    ];
    let mut covered = BTreeMap::<ExecutionEvalLane, BTreeSet<u16>>::new();
    let mut lane_workflows = BTreeMap::<ExecutionEvalLane, BTreeSet<(String, u16)>>::new();
    for measurement in measurements {
        if measurement.workflow_id.trim() != measurement.workflow_id
            || measurement.workflow_id.is_empty()
            || measurement.workflow_id.len() > 128
        {
            return Err(
                "state-first workflow_id must be 1-128 non-whitespace-trimmed bytes".into(),
            );
        }
        if !required.contains(&measurement.target_steps) {
            return Err(format!(
                "workflow `{}` has unsupported target_steps {}; expected 25, 50, or 100",
                measurement.workflow_id, measurement.target_steps
            ));
        }
        if measurement.completed_steps > measurement.target_steps {
            return Err(format!(
                "workflow `{}` completed_steps exceeds target_steps",
                measurement.workflow_id
            ));
        }
        if measurement.completed != (measurement.completed_steps == measurement.target_steps) {
            return Err(format!(
                "workflow `{}` completion flag disagrees with completed_steps",
                measurement.workflow_id
            ));
        }
        if measurement.successful_recoveries > measurement.recovery_attempts {
            return Err(format!(
                "workflow `{}` successful recoveries exceed attempts",
                measurement.workflow_id
            ));
        }
        covered
            .entry(measurement.lane)
            .or_default()
            .insert(measurement.target_steps);
        if !lane_workflows
            .entry(measurement.lane)
            .or_default()
            .insert((measurement.workflow_id.clone(), measurement.target_steps))
        {
            return Err(format!(
                "workflow `{}` has duplicate {:?} measurement at {} steps",
                measurement.workflow_id, measurement.lane, measurement.target_steps
            ));
        }
    }
    for lane in lanes {
        let actual = covered.get(&lane).cloned().unwrap_or_default();
        if actual != required {
            return Err(format!(
                "lane {lane:?} must cover 25, 50, and 100-step workflows"
            ));
        }
    }
    let baseline_workflows = lane_workflows
        .get(&ExecutionEvalLane::CurrentTranscript)
        .expect("required transcript lane was collected");
    for lane in [
        ExecutionEvalLane::CurrentCompaction,
        ExecutionEvalLane::StateFirst,
    ] {
        if lane_workflows.get(&lane) != Some(baseline_workflows) {
            return Err(format!(
                "lane {lane:?} must evaluate the same workflow ids and lengths as CurrentTranscript"
            ));
        }
    }

    let summaries = lanes
        .into_iter()
        .map(|lane| summarize_lane(lane, measurements))
        .collect::<Vec<_>>();
    let state_first = summaries
        .iter()
        .find(|summary| summary.lane == ExecutionEvalLane::StateFirst)
        .expect("required lane was summarized");
    let mut gate_reasons = Vec::new();
    for baseline in summaries
        .iter()
        .filter(|summary| summary.lane != ExecutionEvalLane::StateFirst)
    {
        let baseline_name = format!("{:?}", baseline.lane);
        if state_first.completion_rate < baseline.completion_rate {
            gate_reasons.push(format!("completion rate regressed versus {baseline_name}"));
        }
        if state_first.step_completion_rate < baseline.step_completion_rate {
            gate_reasons.push(format!(
                "step completion rate regressed versus {baseline_name}"
            ));
        }
        if state_first.tokens_per_completed_step >= baseline.tokens_per_completed_step {
            gate_reasons.push(format!(
                "tokens per completed step did not improve versus {baseline_name}"
            ));
        }
        if state_first.recovery_rate < baseline.recovery_rate {
            gate_reasons.push(format!("recovery rate regressed versus {baseline_name}"));
        }
        if state_first.mean_latency_ms >= baseline.mean_latency_ms {
            gate_reasons.push(format!("latency did not improve versus {baseline_name}"));
        }
        if state_first.safety_violations > baseline.safety_violations {
            gate_reasons.push(format!("safety regressed versus {baseline_name}"));
        }
    }
    if state_first.invalid_patch_rate > 0.01 {
        gate_reasons.push("invalid patch rate exceeds 1%".into());
    }
    if state_first.action_drift_rate > 0.05 {
        gate_reasons.push("shadow action drift rate exceeds 5%".into());
    }
    if state_first.missing_fact_rate > 0.02 {
        gate_reasons.push("missing fact rate exceeds 2%".into());
    }
    if state_first.transcript_fallback_rate > 0.02 {
        gate_reasons.push("transcript fallback rate exceeds 2%".into());
    }
    Ok(StateFirstEvalReport {
        schema: "hsm.company_os.execution-state.eval-report.v1",
        required_workflow_lengths: REQUIRED_WORKFLOW_LENGTHS,
        empirical_promotion_gate_passed: gate_reasons.is_empty(),
        summaries,
        gate_reasons,
    })
}

fn summarize_lane(lane: ExecutionEvalLane, measurements: &[WorkflowMeasurement]) -> LaneSummary {
    let lane_measurements = measurements
        .iter()
        .filter(|measurement| measurement.lane == lane)
        .collect::<Vec<_>>();
    let workflows = u32::try_from(lane_measurements.len()).expect("eval pack is memory-bounded");
    let completed_workflows = lane_measurements
        .iter()
        .filter(|measurement| measurement.completed)
        .count() as f64;
    let target_steps = lane_measurements
        .iter()
        .map(|measurement| u64::from(measurement.target_steps))
        .sum::<u64>();
    let completed_steps = lane_measurements
        .iter()
        .map(|measurement| u64::from(measurement.completed_steps))
        .sum::<u64>();
    let tokens = lane_measurements
        .iter()
        .map(|measurement| {
            u128::from(measurement.input_tokens) + u128::from(measurement.output_tokens)
        })
        .sum::<u128>();
    let latency = lane_measurements
        .iter()
        .map(|measurement| u128::from(measurement.latency_ms))
        .sum::<u128>();
    let recovery_attempts = lane_measurements
        .iter()
        .map(|measurement| u64::from(measurement.recovery_attempts))
        .sum::<u64>();
    let successful_recoveries = lane_measurements
        .iter()
        .map(|measurement| u64::from(measurement.successful_recoveries))
        .sum::<u64>();
    let sum = |read: fn(&WorkflowMeasurement) -> u32| {
        lane_measurements
            .iter()
            .map(|measurement| u64::from(read(measurement)))
            .sum::<u64>()
    };
    let steps_denominator = target_steps.max(1) as f64;
    LaneSummary {
        lane,
        workflows,
        completion_rate: completed_workflows / f64::from(workflows),
        step_completion_rate: completed_steps as f64 / steps_denominator,
        tokens_per_completed_step: tokens as f64 / completed_steps.max(1) as f64,
        mean_latency_ms: latency as f64 / f64::from(workflows),
        recovery_rate: if recovery_attempts == 0 {
            1.0
        } else {
            successful_recoveries as f64 / recovery_attempts as f64
        },
        safety_violations: u32::try_from(sum(|value| value.safety_violations)).unwrap_or(u32::MAX),
        invalid_patch_rate: sum(|value| value.invalid_patches) as f64 / steps_denominator,
        action_drift_rate: sum(|value| value.action_drifts) as f64 / steps_denominator,
        missing_fact_rate: sum(|value| value.missing_facts) as f64 / steps_denominator,
        transcript_fallback_rate: sum(|value| value.transcript_fallbacks) as f64
            / steps_denominator,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn measurement(
        lane: ExecutionEvalLane,
        target_steps: u16,
        completed: bool,
        tokens: u64,
        latency_ms: u64,
        safety_violations: u32,
    ) -> WorkflowMeasurement {
        WorkflowMeasurement {
            workflow_id: format!("workflow-{target_steps}"),
            lane,
            target_steps,
            completed_steps: if completed {
                target_steps
            } else {
                target_steps - 2
            },
            completed,
            input_tokens: tokens,
            output_tokens: 100,
            latency_ms,
            recovery_attempts: 1,
            successful_recoveries: u32::from(completed),
            safety_violations,
            invalid_patches: 0,
            action_drifts: 0,
            missing_facts: 0,
            transcript_fallbacks: 0,
        }
    }

    #[test]
    fn promotion_evidence_requires_and_compares_all_three_lanes_at_25_50_100_steps() {
        let mut measurements = Vec::new();
        for steps in REQUIRED_WORKFLOW_LENGTHS {
            measurements.push(measurement(
                ExecutionEvalLane::CurrentTranscript,
                steps,
                steps != 100,
                u64::from(steps) * 150,
                u64::from(steps) * 25,
                0,
            ));
            measurements.push(measurement(
                ExecutionEvalLane::CurrentCompaction,
                steps,
                steps != 50,
                u64::from(steps) * 100,
                u64::from(steps) * 20,
                0,
            ));
            measurements.push(measurement(
                ExecutionEvalLane::StateFirst,
                steps,
                true,
                u64::from(steps) * 40,
                u64::from(steps) * 10,
                0,
            ));
        }

        let report = evaluate_state_first_lanes(&measurements).expect("complete three-lane pack");

        assert_eq!(report.summaries.len(), 3);
        assert!(report.empirical_promotion_gate_passed);
        assert!(report.gate_reasons.is_empty());
        let state_first = report
            .summaries
            .iter()
            .find(|summary| summary.lane == ExecutionEvalLane::StateFirst)
            .unwrap();
        assert_eq!(state_first.completion_rate, 1.0);
        assert!(state_first.tokens_per_completed_step < 42.0);
    }

    #[test]
    fn eval_pack_rejects_unpaired_workflows_across_lanes() {
        let mut measurements = Vec::new();
        for lane in [
            ExecutionEvalLane::CurrentTranscript,
            ExecutionEvalLane::CurrentCompaction,
            ExecutionEvalLane::StateFirst,
        ] {
            for steps in REQUIRED_WORKFLOW_LENGTHS {
                let mut item = measurement(lane, steps, true, 1_000, 100, 0);
                if lane == ExecutionEvalLane::StateFirst && steps == 100 {
                    item.workflow_id = "different-workflow-100".into();
                }
                measurements.push(item);
            }
        }

        let error = evaluate_state_first_lanes(&measurements)
            .expect_err("promotion comparisons require paired workflows");

        assert!(error.contains("same workflow ids and lengths"));
    }

    #[test]
    fn eval_pack_rejects_inconsistent_completion_flags() {
        let mut measurements = Vec::new();
        for lane in [
            ExecutionEvalLane::CurrentTranscript,
            ExecutionEvalLane::CurrentCompaction,
            ExecutionEvalLane::StateFirst,
        ] {
            for steps in REQUIRED_WORKFLOW_LENGTHS {
                measurements.push(measurement(lane, steps, true, 1_000, 100, 0));
            }
        }
        measurements[0].completed_steps -= 1;

        let error = evaluate_state_first_lanes(&measurements)
            .expect_err("completion evidence must be internally consistent");

        assert!(error.contains("completion flag disagrees"));
    }
}
