use super::*;
use crate::company_os::review_manifest::{
    DiffFileStatus, DiffManifestFile, DiffManifestHunk, ReviewCoverage, ReviewEvidence,
    ValidatedReviewFocus,
};

fn fixture(sensitive: bool) -> (ReviewScopeBinding, DiffManifest, ValidatedReviewMap) {
    let scope = ReviewScopeBinding {
        company_id: Uuid::new_v4(),
        task_id: Uuid::new_v4(),
        run_id: Uuid::new_v4(),
        review_artifact_id: Uuid::new_v4(),
        projection_id: Uuid::new_v4(),
        review_map_id: Uuid::new_v4(),
        patch_digest: "a".repeat(64),
        manifest_digest: "b".repeat(64),
    };
    let manifest = DiffManifest {
        schema: "company-os.diff-manifest/v1".into(),
        patch_digest: scope.patch_digest.clone(),
        manifest_digest: scope.manifest_digest.clone(),
        files: vec![DiffManifestFile {
            id: "file:one".into(),
            old_path: Some("src/auth.rs".into()),
            new_path: Some("src/auth.rs".into()),
            display_path: "src/auth.rs".into(),
            status: DiffFileStatus::Modified,
            binary: false,
            sensitive,
            sensitive_reasons: if sensitive {
                vec!["authorization".into()]
            } else {
                Vec::new()
            },
            hunk_ids: vec!["hunk:one".into()],
        }],
        hunks: vec![DiffManifestHunk {
            id: "hunk:one".into(),
            file_id: "file:one".into(),
            old_start: 1,
            old_count: 1,
            new_start: 1,
            new_count: 1,
            header: String::new(),
            physical_start_line: 4,
            physical_end_line: 6,
            additions: 1,
            deletions: 1,
            context_rows: 0,
        }],
        changed_rows: 2,
        untrusted_patch_data: true,
    };
    let map = ValidatedReviewMap {
        schema: "company-os.review-map/v1".into(),
        projection_id: scope.projection_id,
        review_artifact_id: scope.review_artifact_id,
        patch_digest: scope.patch_digest.clone(),
        manifest_digest: scope.manifest_digest.clone(),
        summary: "Authorization behavior changes".into(),
        change_type: "behavioral".into(),
        blast_radius: "request admission".into(),
        focuses: vec![ValidatedReviewFocus {
            id: "focus:auth".into(),
            title: "Authorization transition".into(),
            logical_flow: "request to admission".into(),
            explanation: "Review the boundary".into(),
            reviewer_questions: vec![],
            risk: ReviewRisk::High,
            risk_reasons: vec!["Authority changes".into()],
            tags: vec!["auth".into()],
            hunk_refs: vec!["hunk:one".into()],
            evidence: vec![ReviewEvidence {
                id: "test:auth".into(),
                kind: "test".into(),
                basis: EvidenceBasis::Observed,
                summary: "Exact auth test".into(),
            }],
        }],
        coverage: ReviewCoverage {
            covered_hunks: vec!["hunk:one".into()],
            uncovered_hunks: vec![],
            uncovered_files: vec![],
        },
        evidence_basis_counts: BTreeMap::from([("observed".into(), 1)]),
        authority: "intelligence_only".into(),
    };
    (scope, manifest, map)
}

fn item(
    scope: &ReviewScopeBinding,
    id: &str,
    kind: ReviewEvidenceKind,
    state: ReviewEvidenceState,
) -> TypedReviewEvidence {
    TypedReviewEvidence {
        id: id.into(),
        scope: scope.clone(),
        kind,
        basis: if state == ReviewEvidenceState::Missing {
            EvidenceBasis::Missing
        } else {
            EvidenceBasis::Observed
        },
        state,
        verifier: Some(ReviewVerifierKind::Deterministic),
        summary: format!("evidence {id}"),
        source_ref: Some(format!("company-os://{id}")),
        focus_refs: vec!["focus:auth".into()],
        blocking: false,
    }
}

#[test]
fn readiness_preserves_fail_skip_stale_missing_and_refuses_scalar_authority() {
    let (scope, manifest, map) = fixture(false);
    let evidence = vec![
        item(
            &scope,
            "test:auth",
            ReviewEvidenceKind::Test,
            ReviewEvidenceState::Failed,
        ),
        item(
            &scope,
            "gate:skip",
            ReviewEvidenceKind::Gate,
            ReviewEvidenceState::Skipped,
        ),
        item(
            &scope,
            "criterion:stale",
            ReviewEvidenceKind::AcceptanceCriterion,
            ReviewEvidenceState::Stale,
        ),
        item(
            &scope,
            "criterion:missing",
            ReviewEvidenceKind::AcceptanceCriterion,
            ReviewEvidenceState::Missing,
        ),
        item(
            &scope,
            "verify:independent",
            ReviewEvidenceKind::IndependentVerification,
            ReviewEvidenceState::Missing,
        ),
    ];
    let vector = derive_decision_readiness(
        scope,
        &manifest,
        &map,
        &[ReviewFocusProgressInput {
            focus_id: "focus:auth".into(),
            status: "in_progress".into(),
        }],
        &evidence,
        &[],
        &[],
    )
    .unwrap();
    assert_eq!(vector.tests_and_gates.failed, 1);
    assert_eq!(vector.tests_and_gates.skipped, 1);
    assert_eq!(vector.acceptance_criteria.stale, 1);
    assert_eq!(vector.acceptance_criteria.missing, 1);
    assert_eq!(vector.independent_verification, "missing");
    assert!(!vector.high_risk_focuses_reviewed);
    assert!(!vector.no_known_blockers);
    assert_eq!(vector.scalar_confidence, None);
    assert!(!vector.approval_authority);
    assert!(!vector.task_mutation_authority);
}

#[test]
fn agent_result_cannot_satisfy_deterministic_or_human_rule() {
    let (scope, manifest, map) = fixture(false);
    let mut evidence = vec![
        item(
            &scope,
            "test:auth",
            ReviewEvidenceKind::Test,
            ReviewEvidenceState::Passed,
        ),
        item(
            &scope,
            "criterion:one",
            ReviewEvidenceKind::AcceptanceCriterion,
            ReviewEvidenceState::Passed,
        ),
        item(
            &scope,
            "verify:one",
            ReviewEvidenceKind::IndependentVerification,
            ReviewEvidenceState::Passed,
        ),
    ];
    evidence[2].verifier = Some(ReviewVerifierKind::Human);
    let requirements = vec![
        ReviewRuleRequirement {
            rule_id: "lint".into(),
            rule_version: "1".into(),
            required_verifier: ReviewVerifierKind::Deterministic,
            required: true,
        },
        ReviewRuleRequirement {
            rule_id: "approval".into(),
            rule_version: "1".into(),
            required_verifier: ReviewVerifierKind::Human,
            required: true,
        },
    ];
    let results = requirements
        .iter()
        .map(|requirement| ReviewRuleResult {
            scope: scope.clone(),
            rule_id: requirement.rule_id.clone(),
            rule_version: requirement.rule_version.clone(),
            status: ReviewRuleStatus::NotFound,
            verifier: ReviewVerifierKind::Agent,
            explanation: "agent says clear".into(),
            evidence_refs: vec!["test:auth".into()],
        })
        .collect::<Vec<_>>();
    let vector = derive_decision_readiness(
        scope,
        &manifest,
        &map,
        &[ReviewFocusProgressInput {
            focus_id: "focus:auth".into(),
            status: "reviewed".into(),
        }],
        &evidence,
        &requirements,
        &results,
    )
    .unwrap();
    assert_eq!(vector.unsatisfied_rules, ["lint@1", "approval@1"]);
    assert!(!vector.rule_requirements_satisfied);
}

#[test]
fn exact_scope_and_focus_ids_fail_closed() {
    let (scope, manifest, map) = fixture(false);
    let mut foreign = item(
        &scope,
        "test:auth",
        ReviewEvidenceKind::Test,
        ReviewEvidenceState::Passed,
    );
    foreign.scope.company_id = Uuid::new_v4();
    assert!(
        derive_decision_readiness(scope.clone(), &manifest, &map, &[], &[foreign], &[], &[])
            .unwrap_err()
            .contains("different company/task/run")
    );
    let evidence = item(
        &scope,
        "test:auth",
        ReviewEvidenceKind::Test,
        ReviewEvidenceState::Passed,
    );
    assert!(
        derive_decision_readiness(
            scope,
            &manifest,
            &map,
            &[ReviewFocusProgressInput {
                focus_id: "invented".into(),
                status: "reviewed".into()
            }],
            &[evidence],
            &[],
            &[],
        )
        .unwrap_err()
        .contains("invented focus")
    );
}

#[test]
fn sensitive_change_requires_rollback_and_fully_typed_green_vector_can_clear() {
    let (scope, manifest, map) = fixture(true);
    let mut evidence = vec![
        item(
            &scope,
            "test:auth",
            ReviewEvidenceKind::Test,
            ReviewEvidenceState::Passed,
        ),
        item(
            &scope,
            "criterion:one",
            ReviewEvidenceKind::AcceptanceCriterion,
            ReviewEvidenceState::Passed,
        ),
        item(
            &scope,
            "verify:one",
            ReviewEvidenceKind::IndependentVerification,
            ReviewEvidenceState::Passed,
        ),
    ];
    evidence[2].verifier = Some(ReviewVerifierKind::Human);
    let progress = [ReviewFocusProgressInput {
        focus_id: "focus:auth".into(),
        status: "reviewed".into(),
    }];
    let missing = derive_decision_readiness(
        scope.clone(),
        &manifest,
        &map,
        &progress,
        &evidence,
        &[],
        &[],
    )
    .unwrap();
    assert!(
        missing
            .blocking_reasons
            .contains(&"sensitive_change_without_rollback_evidence".into())
    );
    evidence.push(item(
        &scope,
        "rollback:one",
        ReviewEvidenceKind::Rollback,
        ReviewEvidenceState::Passed,
    ));
    let green =
        derive_decision_readiness(scope, &manifest, &map, &progress, &evidence, &[], &[]).unwrap();
    assert_eq!(green.rollback_evidence, "passed");
    assert!(green.no_known_blockers);
    assert!(green.full_diff_authoritative);
}
