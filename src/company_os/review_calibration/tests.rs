use super::*;

fn outcome(kind: FindingOutcomeKind, pattern: &str) -> ExplicitFindingOutcome {
    ExplicitFindingOutcome {
        id: Uuid::new_v4(),
        annotation_id: Uuid::new_v4(),
        review_artifact_id: Uuid::new_v4(),
        patch_digest: "a".repeat(64),
        pattern_fingerprint: pattern.into(),
        outcome: kind,
        reason: "Explicit reviewer disposition with exact evidence".into(),
        evidence_refs: vec!["review://evidence/one".into()],
    }
}

fn delta(pattern: &str) -> BoundedReviewPolicyDelta {
    BoundedReviewPolicyDelta {
        pattern_fingerprint: pattern.into(),
        action: ReviewPolicyAction::SuppressExactPattern,
        rationale: "Repeated explicit false positives justify exact suppression".into(),
    }
}

fn held_out() -> HeldOutReviewEval {
    HeldOutReviewEval {
        pack_digest: "e".repeat(64),
        artifact_count: 10,
        semantic_anchors: 100,
        retained_semantic_anchors: 100,
        forbidden_omissions: 0,
        baseline_false_positives: 9,
        candidate_false_positives: 4,
        baseline_accepted_yield: 20,
        candidate_accepted_yield: 20,
    }
}

#[test]
fn ignored_progress_cannot_be_expressed_as_a_finding_outcome() {
    assert!(serde_json::from_str::<FindingOutcomeKind>(r#""ignored""#).is_err());
    assert!(!FindingOutcomeKind::Disputed.is_negative_label());
}

#[test]
fn only_explicit_comparable_outcomes_enter_aggregation() {
    let pattern = "b".repeat(64);
    let mut outcomes = vec![
        outcome(FindingOutcomeKind::FalsePositive, &pattern),
        outcome(FindingOutcomeKind::LowValue, &pattern),
        outcome(FindingOutcomeKind::Duplicate, &pattern),
        outcome(FindingOutcomeKind::Accepted, &pattern),
    ];
    let decision =
        evaluate_calibration_candidate(&delta(&pattern), &outcomes, &held_out(), 3).unwrap();
    assert!(decision.eligible_for_human_promotion);
    assert_eq!(decision.support_outcome_ids.len(), 3);
    assert_eq!(decision.counterexample_outcome_ids.len(), 1);
    assert!(decision.human_approval_required);
    outcomes[0].pattern_fingerprint = "c".repeat(64);
    assert!(
        evaluate_calibration_candidate(&delta(&pattern), &outcomes, &held_out(), 3)
            .unwrap_err()
            .contains("not comparable")
    );
}

#[test]
fn sparse_or_counterexample_conflicted_candidates_refuse() {
    let pattern = "b".repeat(64);
    let sparse = vec![
        outcome(FindingOutcomeKind::FalsePositive, &pattern),
        outcome(FindingOutcomeKind::Accepted, &pattern),
    ];
    let decision =
        evaluate_calibration_candidate(&delta(&pattern), &sparse, &held_out(), 3).unwrap();
    assert!(!decision.eligible_for_human_promotion);
    assert!(
        decision
            .refusal_reasons
            .contains(&"minimum_explicit_support_not_met".into())
    );
    assert!(
        decision
            .refusal_reasons
            .contains(&"counterexample_conflict_too_high".into())
    );
}

#[test]
fn held_out_omission_false_positive_and_yield_gates_all_run() {
    let pattern = "b".repeat(64);
    let outcomes = vec![
        outcome(FindingOutcomeKind::FalsePositive, &pattern),
        outcome(FindingOutcomeKind::LowValue, &pattern),
        outcome(FindingOutcomeKind::Duplicate, &pattern),
        outcome(FindingOutcomeKind::Accepted, &pattern),
    ];
    let mut eval = held_out();
    eval.forbidden_omissions = 1;
    eval.retained_semantic_anchors = 97;
    eval.candidate_false_positives = 10;
    eval.candidate_accepted_yield = 19;
    let decision = evaluate_calibration_candidate(&delta(&pattern), &outcomes, &eval, 3).unwrap();
    assert_eq!(decision.refusal_reasons.len(), 4);
    assert!(
        decision
            .refusal_reasons
            .contains(&"held_out_forbidden_omission".into())
    );
    assert!(
        decision
            .refusal_reasons
            .contains(&"held_out_false_positives_regressed".into())
    );
    assert!(
        decision
            .refusal_reasons
            .contains(&"held_out_accepted_finding_yield_regressed".into())
    );
}
