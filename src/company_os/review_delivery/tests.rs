use super::*;
use crate::company_os::review_manifest::{ReviewCoverage, ValidatedReviewMap, parse_diff_manifest};

fn fixture() -> (DiffManifest, ValidatedReviewMap, Uuid, Uuid, String, String) {
    let patch = "diff --git a/src/lib.rs b/src/lib.rs\n--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1 +1 @@\n-old()\n+new()\n";
    let patch_digest = format!("{:x}", Sha256::digest(patch.as_bytes()));
    let manifest = parse_diff_manifest(patch, &patch_digest).unwrap();
    let artifact_id = Uuid::new_v4();
    let map_id = Uuid::new_v4();
    let map_digest = "b".repeat(64);
    let review_map = ValidatedReviewMap {
        schema: "company-os.review-map/v1".into(),
        projection_id: Uuid::new_v4(),
        review_artifact_id: artifact_id,
        patch_digest: patch_digest.clone(),
        manifest_digest: manifest.manifest_digest.clone(),
        summary: "Behavior changed".into(),
        change_type: "behavioral".into(),
        blast_radius: "one file".into(),
        focuses: vec![],
        coverage: ReviewCoverage {
            covered_hunks: vec![manifest.hunks[0].id.clone()],
            uncovered_hunks: vec![],
            uncovered_files: vec![],
        },
        evidence_basis_counts: Default::default(),
        authority: "intelligence_only".into(),
    };
    (
        manifest,
        review_map,
        artifact_id,
        map_id,
        patch_digest,
        map_digest,
    )
}

fn finding(manifest: &DiffManifest, line: u32) -> OutboundFinding {
    OutboundFinding {
        finding_outcome_id: Uuid::new_v4(),
        annotation_id: Uuid::new_v4(),
        hunk_id: manifest.hunks[0].id.clone(),
        path: manifest.files[0].display_path.clone(),
        side: "new".into(),
        start_line: line,
        end_line: line,
        summary: format!("Finding at line {line}"),
    }
}

fn connector() -> ConnectorIdentity {
    ConnectorIdentity {
        connector_id: Uuid::new_v4(),
        account_id: Uuid::new_v4(),
        provider: "github".into(),
        config_digest: "c".repeat(64),
    }
}

fn destination() -> DeliveryDestination {
    DeliveryDestination {
        connector_key: "github".into(),
        account_ref: "primary".into(),
        remote_subject: "owner/repo#42".into(),
    }
}

#[test]
fn preview_is_exact_correlated_deduplicated_and_deterministic() {
    let (manifest, map, artifact_id, map_id, patch_digest, map_digest) = fixture();
    let mut first = finding(&manifest, 1);
    first.finding_outcome_id = Uuid::from_u128(2);
    let mut second = finding(&manifest, 1);
    second.finding_outcome_id = Uuid::from_u128(1);
    let preview = build_delivery_preview(
        artifact_id,
        map_id,
        &patch_digest,
        &map_digest,
        &manifest,
        &map,
        "Two exact findings",
        vec![first.clone(), second.clone()],
        destination(),
        connector(),
    )
    .unwrap();
    assert_eq!(preview.findings[0].finding_outcome_id, Uuid::from_u128(1));
    assert_eq!(preview.findings[1].finding_outcome_id, Uuid::from_u128(2));
    assert!(preview.external_effect_requires_approval);
    assert!(!preview.task_mutation_authority);

    let replay = build_delivery_preview(
        artifact_id,
        map_id,
        &patch_digest,
        &map_digest,
        &manifest,
        &map,
        "Two exact findings",
        vec![second, first],
        destination(),
        preview.connector.clone(),
    )
    .unwrap();
    assert_eq!(preview.payload_digest, replay.payload_digest);

    let mut invented = preview.findings[0].clone();
    invented.hunk_id = "hunk:invented".into();
    assert!(
        build_delivery_preview(
            artifact_id,
            map_id,
            &patch_digest,
            &map_digest,
            &manifest,
            &map,
            "Invented",
            vec![invented],
            destination(),
            connector(),
        )
        .unwrap_err()
        .contains("invented hunk")
    );

    let mut wrong_path = preview.findings[0].clone();
    wrong_path.path = "src/other.rs".into();
    assert!(
        build_delivery_preview(
            artifact_id,
            map_id,
            &patch_digest,
            &map_digest,
            &manifest,
            &map,
            "Wrong path",
            vec![wrong_path],
            destination(),
            connector(),
        )
        .unwrap_err()
        .contains("path does not match")
    );

    let duplicate = preview.findings[0].clone();
    assert!(
        build_delivery_preview(
            artifact_id,
            map_id,
            &patch_digest,
            &map_digest,
            &manifest,
            &map,
            "Duplicate",
            vec![duplicate.clone(), duplicate],
            destination(),
            connector(),
        )
        .unwrap_err()
        .contains("deduplicated")
    );

    let mut forged_side = preview.findings[0].clone();
    forged_side.side = "both".into();
    assert!(
        build_delivery_preview(
            artifact_id,
            map_id,
            &patch_digest,
            &map_digest,
            &manifest,
            &map,
            "Forged side",
            vec![forged_side],
            destination(),
            connector(),
        )
        .unwrap_err()
        .contains("side must be")
    );
}
