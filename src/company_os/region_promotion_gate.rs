//! Promotion-gate comparator for the region runtime (bead `hsm-3c8`, Phase 3).
//!
//! The n6b harness records the incumbent's evidence into
//! `claudedocs/runtime-baseline.json` (schema `hsm.runtime_baseline_evidence`).
//! A candidate runtime — the asupersync-backed one, once it exists — produces
//! the same shape on the same held-out workloads. This module is the
//! apparatus that turns those two records into a promotion DECISION against
//! the bead's own bar, so the gate is satisfiable in principle rather than
//! prose.
//!
//! The bar (bead `hsm-3c8` acceptance, verbatim intent):
//! 1. Correctness is a HARD gate: the candidate must pass every scenario the
//!    incumbent passes. A regression from pass→fail is an automatic block,
//!    no amount of speed/memory can buy it back.
//! 2. Beyond correctness parity, the candidate must show a MATERIAL
//!    improvement in at least one of: cancellation correctness margin,
//!    resident memory, tail latency (p99), or cost. "Material" is an explicit
//!    threshold, not eyeballing.
//! 3. This comparator produces evidence only. It does NOT flip the default —
//!    promotion still requires the independent security + rollback review the
//!    bead and the separate-verifier gate demand. `recommend_promotion` is a
//!    recommendation, never an act.
//!
//! Stable-toolchain, pure: no runtime is executed here; it consumes recorded
//! evidence JSON. That is deliberate — the comparator must be runnable in CI
//! on stable even though a candidate is nightly-only.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Fraction a metric must improve by to count as "material". A 5% p99 or
/// resident-memory win clears real noise (the baseline's own repeats show
/// single-digit-percent run-to-run variation); anything smaller is a tie.
pub const MATERIAL_IMPROVEMENT_FRACTION: f64 = 0.05;

/// One scenario's correctness + tail-latency, projected from the evidence.
#[derive(Debug, Clone, PartialEq)]
struct ScenarioView {
    name: String,
    workload_identity: Option<String>,
    passed: bool,
    p99_ns: Option<u64>,
}

fn scenario_views(evidence: &Value) -> Vec<ScenarioView> {
    evidence
        .get("scenarios")
        .and_then(Value::as_array)
        .map(|scenarios| {
            scenarios
                .iter()
                .filter_map(|scenario| {
                    Some(ScenarioView {
                        name: scenario.get("name")?.as_str()?.to_owned(),
                        workload_identity: scenario
                            .get("workload_identity")
                            .and_then(Value::as_str)
                            .map(str::to_owned),
                        passed: scenario
                            .get("passed")
                            .and_then(Value::as_bool)
                            .unwrap_or(false),
                        p99_ns: scenario
                            .get("latency")
                            .and_then(|latency| latency.get("p99_ns"))
                            .and_then(Value::as_u64),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Worst-case (p99) resident-memory GROWTH across all scenarios, if recorded.
///
/// Growth (each sample's after-minus-before delta, per
/// `harness::runtime_baseline::MemoryStats`) isolates the runtime's own
/// footprint under load. A raw peak-resident-bytes comparison instead mixes
/// in whatever the candidate binary's unrelated baseline image size happens
/// to be, so a candidate with a larger image but genuinely smaller runtime
/// growth would be scored as a regression it did not make.
fn worst_p99_growth_bytes(evidence: &Value) -> Option<u64> {
    evidence
        .get("scenario_memory")
        .and_then(Value::as_object)
        .map(|memory| {
            memory
                .values()
                .filter_map(|entry| entry.get("p99_growth_bytes").and_then(Value::as_u64))
                .max()
                .unwrap_or(0)
        })
        .filter(|value| *value > 0)
}

/// Worst-case p99 across all passing scenarios (the tail the gate cares about).
fn worst_p99_ns(views: &[ScenarioView]) -> Option<u64> {
    views
        .iter()
        .filter(|view| view.passed)
        .filter_map(|view| view.p99_ns)
        .max()
}

/// The gate's verdict, with the reasons behind it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromotionVerdict {
    /// True only when correctness parity holds AND at least one material win.
    pub recommend_promotion: bool,
    /// Scenarios the incumbent passed that the candidate does NOT — any entry
    /// here is an automatic block.
    pub correctness_regressions: Vec<String>,
    /// Scenarios the candidate passes that the incumbent did not.
    pub correctness_gains: Vec<String>,
    /// Human-readable material improvements the candidate demonstrated.
    pub material_improvements: Vec<String>,
    /// Per-scenario latency or aggregate memory regressions at or beyond the
    /// materiality threshold. Any entry blocks recommendation even when a
    /// different aggregate metric improves.
    #[serde(default)]
    pub metric_regressions: Vec<String>,
    /// Why promotion is NOT recommended, when it isn't.
    pub blocking_reasons: Vec<String>,
    /// Artifact-integrity or same-host/session mismatches. Metrics from an
    /// invalid pair are never promotion evidence.
    pub evidence_errors: Vec<String>,
    /// Always present: promotion also requires the out-of-band review.
    pub requires_independent_review: bool,
}

/// Compares a candidate's recorded evidence against the incumbent baseline.
///
/// Neither argument is executed — both are evidence JSON in the
/// `hsm.runtime_baseline_evidence` shape.
#[must_use]
pub fn evaluate_promotion(baseline: &Value, candidate: &Value) -> PromotionVerdict {
    let evidence_errors = validate_evidence_pair(baseline, candidate);
    let base_views = scenario_views(baseline);
    let cand_views = scenario_views(candidate);

    // Correctness gate: every scenario the incumbent passes, the candidate
    // must pass. Missing scenarios count as regressions — you cannot earn
    // parity by not running a test.
    let mut correctness_regressions = Vec::new();
    let mut correctness_gains = Vec::new();
    for base in &base_views {
        if base.passed {
            let candidate_passes = cand_views
                .iter()
                .find(|view| view.name == base.name)
                .map(|view| view.passed)
                .unwrap_or(false);
            if !candidate_passes {
                correctness_regressions.push(base.name.clone());
            }
        }
    }
    for cand in &cand_views {
        if cand.passed {
            let incumbent_passed = base_views
                .iter()
                .find(|view| view.name == cand.name)
                .map(|view| view.passed)
                .unwrap_or(false);
            if !incumbent_passed {
                correctness_gains.push(cand.name.clone());
            }
        }
    }

    // Material-improvement scan (only meaningful once correctness holds, but
    // computed regardless so the report is complete).
    let mut material_improvements = Vec::new();
    if let (Some(base_p99), Some(cand_p99)) = (worst_p99_ns(&base_views), worst_p99_ns(&cand_views))
    {
        if improved_by(base_p99, cand_p99, MATERIAL_IMPROVEMENT_FRACTION) {
            material_improvements.push(format!(
                "worst-case p99 latency {base_p99}ns -> {cand_p99}ns ({}% better)",
                percent_better(base_p99, cand_p99)
            ));
        }
    }
    if let (Some(base_mem), Some(cand_mem)) = (
        worst_p99_growth_bytes(baseline),
        worst_p99_growth_bytes(candidate),
    ) {
        if improved_by(base_mem, cand_mem, MATERIAL_IMPROVEMENT_FRACTION) {
            material_improvements.push(format!(
                "resident memory growth {base_mem}B -> {cand_mem}B ({}% better)",
                percent_better(base_mem, cand_mem)
            ));
        }
    }
    // A cancellation-correctness gain is itself a material improvement.
    if correctness_gains
        .iter()
        .any(|name| name.contains("cancellation"))
    {
        material_improvements.push("new cancellation-scenario coverage passes".to_owned());
    }

    // "Improve one dimension and regress none" is a per-scenario contract.
    // An aggregate worst-tail win must not hide a slower cancellation, drain,
    // or cleanup scenario. Missing/failed scenarios are already handled by
    // the correctness gate above.
    let mut metric_regressions = Vec::new();
    for base in &base_views {
        let Some(base_p99) = base.p99_ns.filter(|value| *value > 0) else {
            continue;
        };
        let Some(candidate_view) = cand_views
            .iter()
            .find(|view| view.name == base.name && view.passed)
        else {
            continue;
        };
        let Some(candidate_p99) = candidate_view.p99_ns else {
            continue;
        };
        if regressed_by(base_p99, candidate_p99, MATERIAL_IMPROVEMENT_FRACTION) {
            metric_regressions.push(format!(
                "latency regression on {}: {base_p99}ns -> {candidate_p99}ns ({}% worse)",
                base.name,
                percent_worse(base_p99, candidate_p99)
            ));
        }
    }
    if let (Some(base_mem), Some(cand_mem)) = (
        worst_p99_growth_bytes(baseline),
        worst_p99_growth_bytes(candidate),
    ) {
        if regressed_by(base_mem, cand_mem, MATERIAL_IMPROVEMENT_FRACTION) {
            metric_regressions.push(format!(
                "resident memory growth regression: {base_mem}B -> {cand_mem}B ({}% worse)",
                percent_worse(base_mem, cand_mem)
            ));
        }
    }

    let mut blocking_reasons = Vec::new();
    if !evidence_errors.is_empty() {
        blocking_reasons.push(format!(
            "invalid comparison evidence: {}",
            evidence_errors.join("; ")
        ));
    }
    if !correctness_regressions.is_empty() {
        blocking_reasons.push(format!(
            "correctness regression on: {}",
            correctness_regressions.join(", ")
        ));
    }
    if !metric_regressions.is_empty() {
        blocking_reasons.push(format!(
            "material metric regression: {}",
            metric_regressions.join("; ")
        ));
    }
    if material_improvements.is_empty() {
        blocking_reasons.push(
            "no material improvement (>=5%) in latency, memory, or cancellation correctness"
                .to_owned(),
        );
    }

    PromotionVerdict {
        recommend_promotion: blocking_reasons.is_empty(),
        correctness_regressions,
        correctness_gains,
        material_improvements,
        metric_regressions,
        blocking_reasons,
        evidence_errors,
        // Never buyable by metrics: the bead requires it unconditionally.
        requires_independent_review: true,
    }
}

fn validate_evidence_pair(baseline: &Value, candidate: &Value) -> Vec<String> {
    let mut errors = Vec::new();
    for (label, evidence, expected_runtime) in [
        ("baseline", baseline, "tokio-stable"),
        ("candidate", candidate, "asupersync-candidate"),
    ] {
        if evidence.get("schema").and_then(Value::as_str)
            != Some("hsm.runtime_baseline_evidence.v4")
        {
            errors.push(format!("{label} schema is not v4"));
        }
        if evidence.get("runtime").and_then(Value::as_str) != Some(expected_runtime) {
            errors.push(format!("{label} runtime is not {expected_runtime}"));
        }
        if evidence.get("all_passed").and_then(Value::as_bool) != Some(true) {
            errors.push(format!("{label} did not pass every scenario"));
        }
        if evidence
            .get("divergent_scenarios")
            .and_then(Value::as_array)
            .is_none_or(|divergent| !divergent.is_empty())
        {
            errors.push(format!("{label} has divergent or missing repeat evidence"));
        }
        if scenario_views(evidence).is_empty() {
            errors.push(format!("{label} contains no scenarios"));
        }
    }

    let baseline_scenarios = scenario_views(baseline);
    let candidate_scenarios = scenario_views(candidate);
    for baseline_scenario in &baseline_scenarios {
        let candidate_identity = candidate_scenarios
            .iter()
            .find(|candidate| candidate.name == baseline_scenario.name)
            .and_then(|candidate| candidate.workload_identity.as_deref());
        let baseline_identity = baseline_scenario.workload_identity.as_deref();
        if baseline_identity.is_none_or(str::is_empty) || baseline_identity != candidate_identity {
            errors.push(format!(
                "scenario {} workload identity differs or is missing",
                baseline_scenario.name
            ));
        }
    }

    for field in ["target", "package_version", "git_head", "config"] {
        let baseline_value = baseline.get(field);
        let candidate_value = candidate.get(field);
        if baseline_value.is_none() || baseline_value != candidate_value {
            errors.push(format!("{field} differs or is missing"));
        }
    }
    for field in ["comparison_session_id", "host_fingerprint_sha256"] {
        let baseline_value = baseline.get(field).and_then(Value::as_str);
        let candidate_value = candidate.get(field).and_then(Value::as_str);
        if baseline_value.is_none_or(str::is_empty) || baseline_value != candidate_value {
            errors.push(format!("{field} differs or is missing"));
        }
    }
    if !candidate
        .get("feature_flags")
        .and_then(Value::as_array)
        .is_some_and(|flags| {
            flags
                .iter()
                .any(|flag| flag.as_str() == Some("asupersync-runtime"))
        })
    {
        errors.push("candidate feature_flags omit asupersync-runtime".to_string());
    }
    if baseline
        .get("feature_flags")
        .and_then(Value::as_array)
        .is_none_or(|flags| {
            flags
                .iter()
                .any(|flag| flag.as_str() == Some("asupersync-runtime"))
        })
    {
        errors.push("baseline feature_flags are missing or include asupersync-runtime".to_string());
    }
    errors
}

fn improved_by(baseline: u64, candidate: u64, fraction: f64) -> bool {
    if baseline == 0 {
        return false;
    }
    let threshold = baseline as f64 * (1.0 - fraction);
    (candidate as f64) <= threshold
}

fn regressed_by(baseline: u64, candidate: u64, fraction: f64) -> bool {
    if baseline == 0 {
        return false;
    }
    let threshold = baseline as f64 * (1.0 + fraction);
    (candidate as f64) >= threshold
}

fn percent_better(baseline: u64, candidate: u64) -> u64 {
    if baseline == 0 {
        return 0;
    }
    let delta = baseline.saturating_sub(candidate) as f64;
    ((delta / baseline as f64) * 100.0).round() as u64
}

fn percent_worse(baseline: u64, candidate: u64) -> u64 {
    if baseline == 0 {
        return 0;
    }
    let delta = candidate.saturating_sub(baseline) as f64;
    ((delta / baseline as f64) * 100.0).round() as u64
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn evidence(runtime: &str, scenarios: Vec<(&str, bool, u64)>, max_resident: u64) -> Value {
        json!({
            "schema": "hsm.runtime_baseline_evidence.v4",
            "runtime": runtime,
            "target": "aarch64-macos",
            "package_version": "0.1.0",
            "git_head": "held-out-head",
            "feature_flags": if runtime == "asupersync-candidate" { vec!["asupersync-runtime"] } else { Vec::<&str>::new() },
            "comparison_session_id": "held-out-session",
            "host_fingerprint_sha256": "held-out-host",
            "config": { "workers": 8, "repeats": 3 },
            "all_passed": scenarios.iter().all(|(_, passed, _)| *passed),
            "divergent_scenarios": [],
            "scenarios": scenarios
                .into_iter()
                .map(|(name, passed, p99)| json!({
                    "name": name,
                    "workload_identity": crate::harness::runtime_baseline::scenario_workload_identity(name),
                    "passed": passed,
                    "latency": { "p99_ns": p99 },
                }))
                .collect::<Vec<_>>(),
            "scenario_memory": {
                "drain": { "max_resident_bytes": max_resident },
            },
        })
    }

    #[test]
    fn the_real_baseline_file_parses_into_scenario_views() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("claudedocs/runtime-baseline.json");
        if !path.exists() {
            eprintln!("skipping: baseline not present at {path:?}");
            return;
        }
        let baseline: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let views = scenario_views(&baseline);
        assert!(views.len() >= 6, "expected the 6 baseline scenarios");
        assert!(
            views.iter().all(|view| view.passed),
            "baseline scenarios all pass"
        );
        assert!(worst_p99_ns(&views).is_some());
    }

    #[test]
    fn a_correctness_regression_blocks_regardless_of_speed() {
        let baseline = evidence(
            "tokio-stable",
            vec![("cancellation_tree_propagation", true, 1_000_000)],
            10_000_000,
        );
        // Candidate is 10x faster but FAILS the scenario the incumbent passed.
        let candidate = evidence(
            "asupersync-candidate",
            vec![("cancellation_tree_propagation", false, 100_000)],
            1_000_000,
        );
        let verdict = evaluate_promotion(&baseline, &candidate);
        assert!(!verdict.recommend_promotion);
        assert_eq!(
            verdict.correctness_regressions,
            vec!["cancellation_tree_propagation"]
        );
        assert!(verdict
            .blocking_reasons
            .iter()
            .any(|reason| reason.contains("correctness regression")));
    }

    #[test]
    fn correctness_parity_without_a_material_win_is_a_tie_not_a_promotion() {
        let baseline = evidence("tokio-stable", vec![("drain", true, 1_000_000)], 10_000_000);
        // Same pass, latency/memory within noise (2% better < 5% threshold).
        let candidate = evidence(
            "asupersync-candidate",
            vec![("drain", true, 980_000)],
            9_800_000,
        );
        let verdict = evaluate_promotion(&baseline, &candidate);
        assert!(!verdict.recommend_promotion);
        assert!(verdict.correctness_regressions.is_empty());
        assert!(verdict.material_improvements.is_empty());
    }

    #[test]
    fn parity_plus_a_material_latency_win_recommends_promotion() {
        let baseline = evidence("tokio-stable", vec![("drain", true, 1_000_000)], 10_000_000);
        // Passes AND is 40% faster at the tail.
        let candidate = evidence(
            "asupersync-candidate",
            vec![("drain", true, 600_000)],
            10_000_000,
        );
        let verdict = evaluate_promotion(&baseline, &candidate);
        assert!(
            verdict.recommend_promotion,
            "{:?}",
            verdict.blocking_reasons
        );
        assert!(verdict
            .material_improvements
            .iter()
            .any(|improvement| improvement.contains("p99 latency")));
        // Even a recommend still demands the out-of-band review.
        assert!(verdict.requires_independent_review);
    }

    #[test]
    fn a_material_per_scenario_latency_regression_blocks_an_overall_tail_win() {
        let baseline = evidence(
            "tokio-stable",
            vec![
                ("cancellation", true, 100_000),
                ("process_cleanup", true, 1_000_000),
            ],
            10_000_000,
        );
        // The worst p99 improves by 10%, but cancellation regresses by 5x.
        // A single aggregate tail must not hide that scenario regression.
        let candidate = evidence(
            "asupersync-candidate",
            vec![
                ("cancellation", true, 500_000),
                ("process_cleanup", true, 900_000),
            ],
            10_000_000,
        );

        let verdict = evaluate_promotion(&baseline, &candidate);
        assert!(!verdict.recommend_promotion);
        assert!(verdict
            .blocking_reasons
            .iter()
            .any(|reason| reason.contains("latency regression on cancellation")));
    }

    #[test]
    fn a_material_memory_win_also_qualifies() {
        let mut baseline = evidence(
            "tokio-stable",
            vec![("backpressure", true, 1_000_000)],
            20_000_000,
        );
        // Same pass + latency, but half the resident memory growth.
        let mut candidate = evidence(
            "asupersync-candidate",
            vec![("backpressure", true, 1_000_000)],
            10_000_000,
        );
        baseline["scenario_memory"]["backpressure"]["p99_growth_bytes"] = json!(20_000_000);
        candidate["scenario_memory"]["backpressure"]["p99_growth_bytes"] = json!(10_000_000);
        let verdict = evaluate_promotion(&baseline, &candidate);
        assert!(
            verdict.recommend_promotion,
            "{:?}",
            verdict.blocking_reasons
        );
        assert!(verdict
            .material_improvements
            .iter()
            .any(|improvement| improvement.contains("resident memory")));
    }

    #[test]
    fn memory_comparison_uses_runtime_growth_not_candidate_image_size() {
        let mut baseline = evidence(
            "tokio-stable",
            vec![("backpressure", true, 1_000_000)],
            8_000_000,
        );
        baseline["scenario_memory"]["backpressure"]["p99_growth_bytes"] = json!(2_000_000);

        // `evidence(runtime, scenarios, max_resident)` takes each scenario as
        // (name, passed, p99_*latency*). Passing the candidate's 24MB resident
        // size as its latency made this a 24x latency regression, which the gate
        // blocks on before it can ever judge memory -- so the test could not
        // reach its own premise. Hold latency equal to the baseline: the point
        // is a larger *image* (24MB vs 8MB) with smaller runtime *growth* (1MB
        // vs 2MB) still promoting.
        let mut candidate = evidence(
            "asupersync-candidate",
            vec![("backpressure", true, 1_000_000)],
            24_000_000,
        );
        candidate["scenario_memory"]["backpressure"]["p99_growth_bytes"] = json!(1_000_000);

        let verdict = evaluate_promotion(&baseline, &candidate);
        assert!(
            verdict.recommend_promotion,
            "fixed candidate image size must not hide a runtime-growth win: {:?}",
            verdict.blocking_reasons
        );
        assert!(verdict
            .material_improvements
            .iter()
            .any(|improvement| improvement.contains("resident memory growth")));
    }

    #[test]
    fn a_new_passing_cancellation_scenario_is_a_material_gain() {
        let baseline = evidence("tokio-stable", vec![("drain", true, 1_000_000)], 10_000_000);
        let candidate = evidence(
            "asupersync-candidate",
            vec![
                ("drain", true, 1_000_000),
                ("cancellation_drain", true, 900_000),
            ],
            10_000_000,
        );
        let verdict = evaluate_promotion(&baseline, &candidate);
        assert!(verdict
            .correctness_gains
            .contains(&"cancellation_drain".to_owned()));
        assert!(verdict.recommend_promotion);
    }

    #[test]
    fn a_candidate_that_skips_a_baseline_scenario_regresses() {
        // Not running a test is not the same as passing it.
        let baseline = evidence(
            "tokio-stable",
            vec![
                ("drain", true, 1_000_000),
                ("orphan_prevention", true, 1_000_000),
            ],
            10_000_000,
        );
        let candidate = evidence(
            "asupersync-candidate",
            vec![("drain", true, 400_000)],
            10_000_000,
        );
        let verdict = evaluate_promotion(&baseline, &candidate);
        assert!(!verdict.recommend_promotion);
        assert_eq!(verdict.correctness_regressions, vec!["orphan_prevention"]);
    }

    #[test]
    fn cross_session_or_cross_host_artifacts_fail_closed() {
        let baseline = evidence("tokio-stable", vec![("drain", true, 1_000_000)], 10_000_000);
        let mut candidate = evidence(
            "asupersync-candidate",
            vec![("drain", true, 400_000)],
            10_000_000,
        );
        candidate["comparison_session_id"] = json!("different-session");
        candidate["host_fingerprint_sha256"] = json!("different-host");

        let verdict = evaluate_promotion(&baseline, &candidate);
        assert!(!verdict.recommend_promotion);
        assert!(verdict
            .evidence_errors
            .iter()
            .any(|error| error.contains("comparison_session_id")));
        assert!(verdict
            .evidence_errors
            .iter()
            .any(|error| error.contains("host_fingerprint")));
    }

    #[test]
    fn mismatched_scenario_workload_identity_fails_closed() {
        let mut baseline = evidence(
            "tokio-stable",
            vec![("cancellation_tree_propagation", true, 1_000_000)],
            10_000_000,
        );
        let mut candidate = evidence(
            "asupersync-candidate",
            vec![("cancellation_tree_propagation", true, 100_000)],
            10_000_000,
        );
        baseline["scenarios"][0]["workload_identity"] =
            json!("company-os.external-task-tree-cancellation.v1");
        candidate["scenarios"][0]["workload_identity"] =
            json!("asupersync.lab-region-tree-cancellation.v1");

        let verdict = evaluate_promotion(&baseline, &candidate);
        assert!(!verdict.recommend_promotion);
        assert!(verdict
            .evidence_errors
            .iter()
            .any(|error| error.contains("workload identity")));
    }
}
