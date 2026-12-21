//! Frozen promotion evidence. This module performs no I/O and never calls a model.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

pub(crate) const SCHEMA: &str = "hsm.si.candidate-effect-evidence/v1";

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Request {
    pub case_id: String,
    pub input_digest: String,
    pub prompt: String,
    pub system: String,
    pub model: String,
    pub temperature: f64,
    pub max_tokens: usize,
    pub candidate_digest: Option<String>,
    pub keywords: Vec<String>,
    pub threshold: f64,
    pub weight: f64,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SettledOutput {
    pub request: Request,
    pub output: String,
    pub output_sha256: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Fixture {
    pub schema: String,
    pub evaluator_version: String,
    pub candidate_digest: String,
    pub dataset_hash: String,
    pub minimum_delta: f64,
    pub baseline: Vec<SettledOutput>,
    pub candidate: Vec<SettledOutput>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Evidence {
    pub sha256: String,
    pub fixture: Fixture,
}

pub(crate) fn output_digest(output: &str) -> String {
    format!("{:x}", Sha256::digest(output.as_bytes()))
}

fn fixture_digest(fixture: &Fixture) -> String {
    // Struct fields and ordered arrays have one serialization; there are no maps.
    format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(fixture).expect("finite fixture"))
    )
}

impl Evidence {
    pub(crate) fn seal(fixture: Fixture) -> Self {
        Self {
            sha256: fixture_digest(&fixture),
            fixture,
        }
    }
}

pub(crate) fn score_output(output: &str, keywords: &[String]) -> f64 {
    let normalized = output.to_ascii_lowercase();
    keywords
        .iter()
        .filter(|keyword| normalized.contains(keyword.as_str()))
        .count() as f64
        / keywords.len() as f64
}

pub(crate) fn decision(
    regressed: bool,
    thresholds_passed: bool,
    delta: f64,
    minimum: f64,
) -> (bool, &'static str) {
    if regressed {
        (false, "candidate_regressed_case")
    } else if !thresholds_passed {
        (false, "candidate_below_case_threshold")
    } else if delta <= minimum {
        (false, "candidate_did_not_strictly_improve")
    } else {
        (true, "candidate_strictly_improved")
    }
}

/// Recompute the recorded decision using only retained fixtures and output bytes.
/// The expected candidate is supplied by the caller; dataset freshness is a
/// separate apply policy, not a dependency of this historical replay.
pub(crate) fn verify_report(
    report: &Value,
    expected_candidate: &str,
) -> Result<Evidence, &'static str> {
    let evidence: Evidence = serde_json::from_value(
        report
            .get("replay_evidence")
            .cloned()
            .ok_or("candidate_effect_evidence_missing")?,
    )
    .map_err(|_| "candidate_effect_evidence_invalid")?;
    let f = &evidence.fixture;
    if f.schema != SCHEMA
        || f.evaluator_version != "hsm.si.candidate-effect/v1"
        || f.candidate_digest != expected_candidate
        || evidence.sha256 != fixture_digest(f)
        || !f.minimum_delta.is_finite()
        || !(0.0..=1.0).contains(&f.minimum_delta)
        || f.baseline.is_empty()
        || f.baseline.len() > 200
        || f.baseline.len() != f.candidate.len()
    {
        return Err("candidate_effect_evidence_binding_mismatch");
    }
    let mut seen = BTreeSet::new();
    let (mut baseline_sum, mut candidate_sum, mut weight_sum) = (0.0, 0.0, 0.0);
    let (mut no_regression, mut thresholds_passed) = (true, true);
    for (baseline, candidate) in f.baseline.iter().zip(&f.candidate) {
        let (b, c) = (&baseline.request, &candidate.request);
        if !seen.insert(&b.case_id)
            || b.case_id != c.case_id
            || b.input_digest != c.input_digest
            || b.prompt != c.prompt
            || b.model != c.model
            || b.temperature != c.temperature
            || b.max_tokens != c.max_tokens
            || b.keywords != c.keywords
            || b.threshold != c.threshold
            || b.weight != c.weight
            || b.candidate_digest.is_some()
            || c.candidate_digest.as_deref() != Some(expected_candidate)
            || b.keywords.is_empty()
            || b.keywords.iter().any(|keyword| keyword.is_empty())
            || !b.threshold.is_finite()
            || !(0.0..=1.0).contains(&b.threshold)
            || !b.weight.is_finite()
            || b.weight <= 0.0
            || baseline.output_sha256 != output_digest(&baseline.output)
            || candidate.output_sha256 != output_digest(&candidate.output)
        {
            return Err("candidate_effect_output_or_fixture_mismatch");
        }
        let bs = score_output(&baseline.output, &b.keywords);
        let cs = score_output(&candidate.output, &c.keywords);
        baseline_sum += bs * b.weight;
        candidate_sum += cs * c.weight;
        weight_sum += b.weight;
        no_regression &= cs + f64::EPSILON >= bs;
        thresholds_passed &= cs >= c.threshold;
    }
    let baseline_mean = baseline_sum / weight_sum;
    let candidate_mean = candidate_sum / weight_sum;
    let delta = candidate_mean - baseline_mean;
    if !weight_sum.is_finite()
        || !baseline_mean.is_finite()
        || !candidate_mean.is_finite()
        || !delta.is_finite()
    {
        return Err("candidate_effect_nonfinite_metrics");
    }
    let (passed, reason) = decision(!no_regression, thresholds_passed, delta, f.minimum_delta);
    for (key, expected) in [
        ("evaluated", json!(true)),
        ("passed", json!(passed)),
        ("reason", json!(reason)),
        ("dataset_hash", json!(f.dataset_hash)),
        ("candidate_digest", json!(expected_candidate)),
        ("evaluator_version", json!(f.evaluator_version)),
        ("raw_outputs_omitted", json!(false)),
        ("paired_sample_count", json!(f.baseline.len())),
        ("minimum_delta", json!(f.minimum_delta)),
        ("baseline_mean_score", json!(baseline_mean)),
        ("candidate_mean_score", json!(candidate_mean)),
        ("metric_delta", json!(delta)),
        ("no_case_regressed", json!(no_regression)),
        ("all_candidate_thresholds_passed", json!(thresholds_passed)),
    ] {
        let matches = if expected.is_number() {
            report.get(key).and_then(Value::as_f64) == expected.as_f64()
        } else {
            report.get(key) == Some(&expected)
        };
        if !matches {
            return Err("candidate_effect_recomputed_verdict_mismatch");
        }
    }
    if !passed {
        return Err("candidate_effect_replay_rejected");
    }
    Ok(evidence)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn passing_report() -> Value {
        let request = Request {
            case_id: "release#0".into(),
            input_digest: "a".repeat(64),
            prompt: "Assess release".into(),
            system: "baseline instruction".into(),
            model: "frozen-provider/model".into(),
            temperature: 0.0,
            max_tokens: 400,
            candidate_digest: None,
            keywords: vec!["pass".into()],
            threshold: 1.0,
            weight: 1.0,
        };
        let mut candidate_request = request.clone();
        candidate_request.candidate_digest = Some("b".repeat(64));
        candidate_request.system = "candidate instruction".into();
        let evidence = Evidence::seal(Fixture {
            schema: SCHEMA.into(),
            evaluator_version: "hsm.si.candidate-effect/v1".into(),
            candidate_digest: "b".repeat(64),
            dataset_hash: "c".repeat(64),
            minimum_delta: 0.01,
            baseline: vec![SettledOutput {
                request,
                output: "UNSAFE".into(),
                output_sha256: output_digest("UNSAFE"),
            }],
            candidate: vec![SettledOutput {
                request: candidate_request,
                output: "PASS".into(),
                output_sha256: output_digest("PASS"),
            }],
        });
        json!({
            "evaluated":true,"passed":true,"reason":"candidate_strictly_improved",
            "evaluator_version":"hsm.si.candidate-effect/v1","candidate_digest":"b".repeat(64),
            "dataset_hash":"c".repeat(64),"raw_outputs_omitted":false,"paired_sample_count":1,
            "minimum_delta":0.01,"baseline_mean_score":0.0,"candidate_mean_score":1.0,
            "metric_delta":1.0,"no_case_regressed":true,"all_candidate_thresholds_passed":true,
            "replay_evidence":evidence,
        })
    }

    #[test]
    fn frozen_outputs_reproduce_decision_after_serialization_without_a_model() {
        let report: Value =
            serde_json::from_slice(&serde_json::to_vec(&passing_report()).unwrap()).unwrap();
        let evidence = verify_report(&report, &"b".repeat(64)).expect("frozen evidence passes");
        assert_eq!(evidence.fixture.candidate[0].output, "PASS");
        assert_eq!(
            verify_report(&report, &"b".repeat(64)).unwrap().sha256,
            evidence.sha256
        );
    }

    #[test]
    fn legacy_pass_without_retained_output_is_refused() {
        let mut report = passing_report();
        report.as_object_mut().unwrap().remove("replay_evidence");
        assert_eq!(
            verify_report(&report, &"b".repeat(64)).unwrap_err(),
            "candidate_effect_evidence_missing"
        );
    }

    #[test]
    fn modified_output_is_refused_even_if_outer_fixture_is_resealed() {
        let mut report = passing_report();
        let mut evidence: Evidence =
            serde_json::from_value(report["replay_evidence"].clone()).unwrap();
        evidence.fixture.candidate[0].output = "PASS with substituted bytes".into();
        report["replay_evidence"] = serde_json::to_value(Evidence::seal(evidence.fixture)).unwrap();
        assert_eq!(
            verify_report(&report, &"b".repeat(64)).unwrap_err(),
            "candidate_effect_output_or_fixture_mismatch"
        );
    }

    #[test]
    fn stored_score_cannot_override_recomputed_output_score() {
        let mut report = passing_report();
        report["candidate_mean_score"] = json!(0.8);
        assert_eq!(
            verify_report(&report, &"b".repeat(64)).unwrap_err(),
            "candidate_effect_recomputed_verdict_mismatch"
        );
    }

    #[test]
    fn changed_candidate_or_fixture_cannot_reuse_the_original_decision() {
        let mut report = passing_report();
        assert_eq!(
            verify_report(&report, &"d".repeat(64)).unwrap_err(),
            "candidate_effect_evidence_binding_mismatch"
        );
        report["replay_evidence"]["fixture"]["minimum_delta"] = json!(0.0);
        assert_eq!(
            verify_report(&report, &"b".repeat(64)).unwrap_err(),
            "candidate_effect_evidence_binding_mismatch"
        );
    }
}
