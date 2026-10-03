//! Versioned Review Control Tower rollout evaluation.

use std::time::Instant;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::company_os::{
    reading_diff::{
        CoordinateKind, PhysicalLineRange, ReadingCompilerPolicy, ReadingDiffOutcome,
        ReadingPlanProposal, compile_reading_diff_or_fallback,
    },
    review_manifest::parse_diff_manifest,
};

const CANONICAL_PACK_ID: &str = "hsm-review-control-tower-historical-v1";
const CANONICAL_PACK_VERSION: u32 = 1;
const CANONICAL_PACK_DIGEST: &str =
    "698d0894cfa20b4cfa47bbff43c0e8912fe013ff9d26e75bf98a4026c9364bcf";

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewEvalThresholds {
    pub minimum_semantic_anchor_recall: f64,
    pub maximum_forbidden_omissions: usize,
    pub maximum_coordinate_failures: usize,
    pub minimum_sensitive_fallbacks: usize,
    pub maximum_deterministic_latency_ms: u128,
    pub maximum_provider_tokens: u64,
    pub maximum_provider_cost_microusd: u64,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewEvalCase {
    pub id: String,
    pub historical_ref: String,
    pub source_digest: String,
    pub patch: String,
    pub compress_exact_lines: Vec<String>,
    pub semantic_anchors: Vec<String>,
    pub forbidden_omissions: Vec<String>,
    pub expects_sensitive_path: bool,
    pub expects_full_diff_fallback: bool,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewEvalPack {
    pub schema: String,
    pub pack_id: String,
    pub version: u32,
    pub thresholds: ReviewEvalThresholds,
    pub cases: Vec<ReviewEvalCase>,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct ReviewEvalReport {
    pub schema: String,
    pub pack_id: String,
    pub pack_version: u32,
    pub pack_digest: String,
    pub case_count: usize,
    pub semantic_anchors: usize,
    pub retained_semantic_anchors: usize,
    pub semantic_anchor_recall: f64,
    pub forbidden_omissions: usize,
    pub coordinate_failures: usize,
    pub sensitive_fallbacks: usize,
    pub deterministic_latency_ms: u128,
    pub provider_tokens: u64,
    pub provider_cost_microusd: u64,
    pub passed: bool,
    pub refusal_reasons: Vec<String>,
}

pub fn evaluate_review_pack(encoded: &str) -> Result<ReviewEvalReport, String> {
    let started = Instant::now();
    let encoded_digest = format!("{:x}", Sha256::digest(encoded.as_bytes()));
    if encoded_digest != CANONICAL_PACK_DIGEST {
        return Err("review eval pack digest is not the pinned canonical v1 digest".into());
    }
    let pack: ReviewEvalPack = serde_json::from_str(encoded).map_err(|error| error.to_string())?;
    if pack.schema != "company-os.review-intelligence-eval-pack/v1"
        || pack.pack_id != CANONICAL_PACK_ID
        || pack.version != CANONICAL_PACK_VERSION
        || pack.cases.is_empty()
        || pack.cases.len() > 256
    {
        return Err("review eval pack identity or case count is invalid".into());
    }
    if pack.thresholds.minimum_semantic_anchor_recall != 1.0
        || pack.thresholds.maximum_forbidden_omissions != 0
        || pack.thresholds.maximum_coordinate_failures != 0
        || pack.thresholds.minimum_sensitive_fallbacks < 1
        || pack.thresholds.maximum_deterministic_latency_ms == 0
        || pack.thresholds.maximum_deterministic_latency_ms > 2_000
        || pack.thresholds.maximum_provider_tokens != 0
        || pack.thresholds.maximum_provider_cost_microusd != 0
    {
        return Err("review eval thresholds are invalid or permit hidden provider spend".into());
    }
    let mut semantic_anchors = 0;
    let mut retained_semantic_anchors = 0;
    let mut forbidden_omissions = 0;
    let mut coordinate_failures = 0;
    let mut sensitive_fallbacks = 0;
    let mut case_ids = std::collections::BTreeSet::new();
    for case in &pack.cases {
        validate_case(case)?;
        if !case_ids.insert(case.id.as_str()) {
            return Err("review eval case ids must be unique".into());
        }
        let patch_digest = format!("{:x}", Sha256::digest(case.patch.as_bytes()));
        if patch_digest != case.source_digest {
            return Err(format!("eval case {} source digest is invalid", case.id));
        }
        let manifest = parse_diff_manifest(&case.patch, &patch_digest)?;
        if manifest.files.iter().any(|file| file.sensitive) != case.expects_sensitive_path {
            return Err(format!(
                "eval case {} sensitive-path expectation does not match the manifest",
                case.id
            ));
        }
        let lines = case.patch.lines().collect::<Vec<_>>();
        let mut remove = Vec::new();
        for exact in &case.compress_exact_lines {
            let matches = lines
                .iter()
                .enumerate()
                .filter(|(_, line)| *line == exact)
                .map(|(index, _)| index as u32 + 1)
                .collect::<Vec<_>>();
            if matches.len() != 1 {
                return Err(format!(
                    "eval case {} compression target must occur exactly once",
                    case.id
                ));
            }
            remove.push(PhysicalLineRange {
                start_line: matches[0],
                end_line: matches[0],
            });
        }
        let outcome = compile_reading_diff_or_fallback(
            &case.patch,
            &manifest,
            ReadingPlanProposal {
                patch_digest: manifest.patch_digest.clone(),
                manifest_digest: manifest.manifest_digest.clone(),
                summary: format!("Historical eval case {}", case.id),
                remove,
                fold: vec![],
                elide: vec![],
            },
            &ReadingCompilerPolicy::default(),
        );
        let (effective, fallback) = match &outcome {
            ReadingDiffOutcome::Reading { projection } => {
                coordinate_failures += coordinate_failures_for(
                    &case.patch,
                    &projection.output,
                    &projection.coordinate_map,
                );
                (projection.output.as_str(), false)
            }
            ReadingDiffOutcome::FullDiffFallback {
                full_diff_authoritative,
                reading_rendered,
                ..
            } => {
                if !full_diff_authoritative || *reading_rendered {
                    coordinate_failures += 1;
                }
                (case.patch.as_str(), true)
            }
        };
        if fallback != case.expects_full_diff_fallback {
            return Err(format!(
                "eval case {} produced the wrong fallback outcome",
                case.id
            ));
        }
        if fallback && case.expects_sensitive_path {
            sensitive_fallbacks += 1;
        }
        semantic_anchors += case.semantic_anchors.len();
        retained_semantic_anchors += case
            .semantic_anchors
            .iter()
            .filter(|anchor| effective.contains(anchor.as_str()))
            .count();
        forbidden_omissions += case
            .forbidden_omissions
            .iter()
            .filter(|anchor| !effective.contains(anchor.as_str()))
            .count();
    }
    let semantic_anchor_recall = if semantic_anchors == 0 {
        0.0
    } else {
        retained_semantic_anchors as f64 / semantic_anchors as f64
    };
    let deterministic_latency_ms = started.elapsed().as_millis();
    let mut refusal_reasons = Vec::new();
    if semantic_anchor_recall < pack.thresholds.minimum_semantic_anchor_recall {
        refusal_reasons.push("semantic_anchor_recall_below_threshold".into());
    }
    if forbidden_omissions > pack.thresholds.maximum_forbidden_omissions {
        refusal_reasons.push("forbidden_omission_threshold_exceeded".into());
    }
    if coordinate_failures > pack.thresholds.maximum_coordinate_failures {
        refusal_reasons.push("coordinate_failure_threshold_exceeded".into());
    }
    if sensitive_fallbacks < pack.thresholds.minimum_sensitive_fallbacks {
        refusal_reasons.push("sensitive_fallback_threshold_not_met".into());
    }
    if deterministic_latency_ms > pack.thresholds.maximum_deterministic_latency_ms {
        refusal_reasons.push("deterministic_latency_budget_exceeded".into());
    }
    let provider_tokens = 0;
    let provider_cost_microusd = 0;
    if provider_tokens > pack.thresholds.maximum_provider_tokens
        || provider_cost_microusd > pack.thresholds.maximum_provider_cost_microusd
    {
        refusal_reasons.push("provider_cost_budget_exceeded".into());
    }
    Ok(ReviewEvalReport {
        schema: "company-os.review-intelligence-eval-report/v1".into(),
        pack_id: pack.pack_id,
        pack_version: pack.version,
        pack_digest: encoded_digest,
        case_count: pack.cases.len(),
        semantic_anchors,
        retained_semantic_anchors,
        semantic_anchor_recall,
        forbidden_omissions,
        coordinate_failures,
        sensitive_fallbacks,
        deterministic_latency_ms,
        provider_tokens,
        provider_cost_microusd,
        passed: refusal_reasons.is_empty(),
        refusal_reasons,
    })
}

fn validate_case(case: &ReviewEvalCase) -> Result<(), String> {
    for (label, value, max) in [
        ("case id", case.id.as_str(), 128),
        ("historical ref", case.historical_ref.as_str(), 512),
    ] {
        if value.trim().is_empty() || value.len() > max || value.chars().any(char::is_control) {
            return Err(format!("review eval {label} is invalid"));
        }
    }
    if case.patch.len() > 512 * 1024
        || case.semantic_anchors.is_empty()
        || case.semantic_anchors.len() > 256
        || case.forbidden_omissions.is_empty()
        || case.forbidden_omissions.len() > 256
    {
        return Err(format!("review eval case {} exceeds its bounds", case.id));
    }
    let valid_digest = case.source_digest.len() == 64
        && case
            .source_digest
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte));
    if !valid_digest {
        return Err(format!(
            "review eval case {} source digest is invalid",
            case.id
        ));
    }
    for (label, values) in [
        ("semantic anchors", &case.semantic_anchors),
        ("forbidden omissions", &case.forbidden_omissions),
        ("compression targets", &case.compress_exact_lines),
    ] {
        let normalized = values
            .iter()
            .map(|value| value.trim())
            .collect::<std::collections::BTreeSet<_>>();
        if normalized.len() != values.len() || normalized.iter().any(|value| value.is_empty()) {
            return Err(format!(
                "review eval case {} has empty or duplicate {label}",
                case.id
            ));
        }
    }
    Ok(())
}

fn coordinate_failures_for(
    patch: &str,
    output: &str,
    coordinates: &[crate::company_os::reading_diff::ReadingCoordinate],
) -> usize {
    // The compiler maps physical rows from `split('\n')`, including the final
    // empty row of a newline-terminated patch/output. Validate the same domain.
    let source = patch.split('\n').collect::<Vec<_>>();
    let rendered = output.split('\n').collect::<Vec<_>>();
    let mut failures = coordinates
        .iter()
        .filter(|coordinate| match coordinate.kind {
            CoordinateKind::Source => {
                let original = coordinate
                    .original_start_line
                    .and_then(|line| source.get((line - 1) as usize));
                let projected = rendered.get((coordinate.output_line - 1) as usize);
                original != projected
                    || coordinate.original_start_line != coordinate.original_end_line
            }
            CoordinateKind::OmissionMarker | CoordinateKind::ElisionProjection => {
                coordinate.original_start_line.is_none()
                    || coordinate.original_end_line.is_none()
                    || coordinate.file_id.is_none()
                    || coordinate.hunk_id.is_none()
            }
            CoordinateKind::Banner => coordinate.original_start_line.is_some(),
        })
        .count();
    let mut output_coverage = vec![0_u16; rendered.len()];
    let mut source_coverage = vec![0_u16; source.len()];
    for coordinate in coordinates {
        if let Some(slot) = coordinate
            .output_line
            .checked_sub(1)
            .and_then(|line| output_coverage.get_mut(line as usize))
        {
            *slot += 1;
        } else {
            failures += 1;
        }
        if let (Some(start), Some(end)) =
            (coordinate.original_start_line, coordinate.original_end_line)
        {
            for line in start..=end {
                if let Some(slot) = line
                    .checked_sub(1)
                    .and_then(|line| source_coverage.get_mut(line as usize))
                {
                    *slot += 1;
                } else {
                    failures += 1;
                }
            }
        }
    }
    failures
        + output_coverage.iter().filter(|count| **count != 1).count()
        + source_coverage.iter().filter(|count| **count != 1).count()
}

#[cfg(test)]
mod tests {
    use super::*;

    const PACK: &str = include_str!("../../config/review-control-tower/eval-pack-v1.json");

    #[test]
    fn versioned_historical_pack_meets_rollout_thresholds_without_provider_spend() {
        let report = evaluate_review_pack(PACK).unwrap();
        assert!(report.passed, "{:?}", report.refusal_reasons);
        assert_eq!(report.case_count, 3);
        assert_eq!(report.semantic_anchor_recall, 1.0);
        assert_eq!(report.forbidden_omissions, 0);
        assert_eq!(report.coordinate_failures, 0);
        assert_eq!(report.sensitive_fallbacks, 1);
        assert_eq!(report.provider_tokens, 0);
        assert_eq!(report.provider_cost_microusd, 0);
    }

    #[test]
    fn threshold_regressions_remain_visible_and_fail_closed() {
        let mut raw: serde_json::Value = serde_json::from_str(PACK).unwrap();
        raw["cases"][0]["semantic_anchors"] = serde_json::json!(["invented-anchor"]);
        assert!(
            evaluate_review_pack(&raw.to_string())
                .unwrap_err()
                .contains("pinned canonical")
        );
    }

    #[test]
    fn relaxed_thresholds_and_duplicate_anchors_cannot_define_a_rollout_pack() {
        let mut raw: serde_json::Value = serde_json::from_str(PACK).unwrap();
        raw["thresholds"]["minimum_semantic_anchor_recall"] = serde_json::json!(0.5);
        assert!(evaluate_review_pack(&raw.to_string()).is_err());
        let mut raw: serde_json::Value = serde_json::from_str(PACK).unwrap();
        raw["cases"][0]["semantic_anchors"] =
            serde_json::json!(["lock_mutation_authority_tx", "lock_mutation_authority_tx"]);
        assert!(evaluate_review_pack(&raw.to_string()).is_err());
    }
}
