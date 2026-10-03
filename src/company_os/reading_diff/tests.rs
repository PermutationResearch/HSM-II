use super::*;
use crate::company_os::review_manifest::parse_diff_manifest;
use sha2::{Digest, Sha256};

fn manifest(patch: &str) -> DiffManifest {
    let digest = format!("{:x}", Sha256::digest(patch.as_bytes()));
    parse_diff_manifest(patch, &digest).unwrap()
}

fn plan(manifest: &DiffManifest) -> ReadingPlanProposal {
    ReadingPlanProposal {
        patch_digest: manifest.patch_digest.clone(),
        manifest_digest: manifest.manifest_digest.clone(),
        summary: "Focused reading projection".into(),
        remove: vec![],
        fold: vec![],
        elide: vec![],
    }
}

const PATCH: &str = "diff --git a/src/lib.rs b/src/lib.rs\n--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1,4 +1,5 @@\n-use old::Thing;\n+use new::Thing;\n context();\n-repeat(1);\n-repeat(2);\n+repeat_new(1);\n+repeat_new(2);\n+authorize(token_secret_value);\n";

#[test]
fn empty_plan_retains_imports_and_labels_output_non_applicable() {
    let manifest = manifest(PATCH);
    let compiled = compile_reading_diff(
        PATCH,
        &manifest,
        plan(&manifest),
        &ReadingCompilerPolicy::default(),
    )
    .unwrap();
    assert!(compiled.output.starts_with(BANNER));
    assert!(compiled.output.contains("-use old::Thing;"));
    assert!(compiled.output.contains("+use new::Thing;"));
    assert!(compiled.non_applicable);
    assert!(compiled.full_diff_authoritative);
    assert_eq!(
        compiled.retention.original_changed_rows,
        compiled.retention.retained_changed_rows
    );
    for coordinate in compiled
        .coordinate_map
        .iter()
        .filter(|coordinate| coordinate.kind == CoordinateKind::Source)
    {
        let original = PATCH
            .split('\n')
            .nth((coordinate.original_start_line.unwrap() - 1) as usize)
            .unwrap();
        let output = compiled
            .output
            .split('\n')
            .nth((coordinate.output_line - 1) as usize)
            .unwrap();
        assert_eq!(output, original);
    }
}

#[test]
fn folds_same_polarity_and_maps_marker_back_to_exact_source_range() {
    let manifest = manifest(PATCH);
    let lines = PATCH.split('\n').collect::<Vec<_>>();
    let additions = lines
        .iter()
        .enumerate()
        .filter(|(_, line)| line.starts_with("+repeat_new"))
        .map(|(index, _)| index as u32 + 1)
        .collect::<Vec<_>>();
    let mut proposal = plan(&manifest);
    proposal.fold.push(FoldOperation {
        range: PhysicalLineRange {
            start_line: additions[0],
            end_line: additions[1],
        },
    });
    let compiled = compile_reading_diff(
        PATCH,
        &manifest,
        proposal,
        &ReadingCompilerPolicy::default(),
    )
    .unwrap();
    assert!(
        compiled
            .output
            .contains("+… 2 same-polarity lines folded …")
    );
    let marker = compiled
        .coordinate_map
        .iter()
        .find(|coordinate| coordinate.kind == CoordinateKind::OmissionMarker)
        .unwrap();
    assert_eq!(
        (marker.original_start_line, marker.original_end_line),
        (Some(additions[0]), Some(additions[1]))
    );
    assert_eq!(
        compiled.retention.retained_changed_rows,
        manifest.changed_rows - 2
    );
}

#[test]
fn elision_is_an_exact_utf8_source_projection_and_invalid_substrings_refuse_atomically() {
    let manifest = manifest(PATCH);
    let physical_line = PATCH
        .split('\n')
        .position(|line| line.contains("token_secret_value"))
        .unwrap() as u32
        + 1;
    let mut proposal = plan(&manifest);
    proposal.elide.push(ElideOperation {
        physical_line,
        old_substring: "token_secret_value".into(),
        keep_prefix_bytes: 5,
        keep_suffix_bytes: 5,
    });
    let compiled = compile_reading_diff(
        PATCH,
        &manifest,
        proposal.clone(),
        &ReadingCompilerPolicy::default(),
    )
    .unwrap();
    assert!(compiled.output.contains("authorize(token…value);"));
    assert!(!compiled.output.contains("token_secret_value"));
    let coordinate = compiled
        .coordinate_map
        .iter()
        .find(|coordinate| coordinate.kind == CoordinateKind::ElisionProjection)
        .unwrap();
    assert_eq!(coordinate.original_start_line, Some(physical_line));
    proposal.elide[0].old_substring = "model-authored replacement".into();
    assert!(
        compile_reading_diff(
            PATCH,
            &manifest,
            proposal,
            &ReadingCompilerPolicy::default()
        )
        .unwrap_err()
        .contains("exactly once")
    );
}

#[test]
fn sensitive_paths_default_to_full_retention_until_exact_policy_allows_them() {
    let patch = "diff --git a/src/auth/token.rs b/src/auth/token.rs\n--- a/src/auth/token.rs\n+++ b/src/auth/token.rs\n@@ -1 +1 @@\n-old_check();\n+new_check();\n";
    let manifest = manifest(patch);
    assert!(manifest.files[0].sensitive);
    let physical = manifest.hunks[0].physical_start_line + 1;
    let mut proposal = plan(&manifest);
    proposal.remove.push(PhysicalLineRange {
        start_line: physical,
        end_line: physical,
    });
    assert!(
        compile_reading_diff(
            patch,
            &manifest,
            proposal.clone(),
            &ReadingCompilerPolicy::default()
        )
        .unwrap_err()
        .contains("sensitive file")
    );
    let policy = ReadingCompilerPolicy {
        allow_sensitive_file_ids: BTreeSet::from([manifest.files[0].id.clone()]),
    };
    let compiled = compile_reading_diff(patch, &manifest, proposal, &policy).unwrap();
    assert!(compiled.sensitive_compression_used);
}

#[test]
fn exact_moves_require_symmetric_addition_and_deletion_treatment() {
    let patch = "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1 +0,0 @@\n-moved();\ndiff --git a/src/b.rs b/src/b.rs\n--- a/src/b.rs\n+++ b/src/b.rs\n@@ -0,0 +1 @@\n+moved();\n";
    let manifest = manifest(patch);
    let lines = patch.split('\n').collect::<Vec<_>>();
    let moved = lines
        .iter()
        .enumerate()
        .filter(|(_, line)| line.ends_with("moved();"))
        .map(|(index, _)| index as u32 + 1)
        .collect::<Vec<_>>();
    let mut asymmetric = plan(&manifest);
    asymmetric.remove.push(PhysicalLineRange {
        start_line: moved[0],
        end_line: moved[0],
    });
    assert!(
        compile_reading_diff(
            patch,
            &manifest,
            asymmetric,
            &ReadingCompilerPolicy::default()
        )
        .unwrap_err()
        .contains("symmetric treatment")
    );
    let mut symmetric = plan(&manifest);
    for physical in moved {
        symmetric.remove.push(PhysicalLineRange {
            start_line: physical,
            end_line: physical,
        });
    }
    assert!(
        compile_reading_diff(
            patch,
            &manifest,
            symmetric,
            &ReadingCompilerPolicy::default()
        )
        .is_ok()
    );
}

#[test]
fn overlap_headers_cross_hunk_and_mixed_polarity_fail_closed() {
    let manifest = manifest(PATCH);
    let hunk = &manifest.hunks[0];
    let mut header = plan(&manifest);
    header.remove.push(PhysicalLineRange {
        start_line: hunk.physical_start_line,
        end_line: hunk.physical_start_line,
    });
    assert!(
        compile_reading_diff(PATCH, &manifest, header, &ReadingCompilerPolicy::default())
            .unwrap_err()
            .contains("body rows")
    );
    let mut mixed = plan(&manifest);
    mixed.fold.push(FoldOperation {
        range: PhysicalLineRange {
            start_line: hunk.physical_start_line + 1,
            end_line: hunk.physical_start_line + 2,
        },
    });
    assert!(
        compile_reading_diff(PATCH, &manifest, mixed, &ReadingCompilerPolicy::default())
            .unwrap_err()
            .contains("polarity")
    );
    let mut overlap = plan(&manifest);
    overlap.remove.push(PhysicalLineRange {
        start_line: hunk.physical_start_line + 1,
        end_line: hunk.physical_start_line + 2,
    });
    overlap.elide.push(ElideOperation {
        physical_line: hunk.physical_start_line + 2,
        old_substring: "use".into(),
        keep_prefix_bytes: 1,
        keep_suffix_bytes: 1,
    });
    assert!(
        compile_reading_diff(PATCH, &manifest, overlap, &ReadingCompilerPolicy::default())
            .unwrap_err()
            .contains("overlap")
    );
    let mut invalid = plan(&manifest);
    invalid.remove.push(PhysicalLineRange {
        start_line: hunk.physical_start_line,
        end_line: hunk.physical_start_line,
    });
    let fallback = compile_reading_diff_or_fallback(
        PATCH,
        &manifest,
        invalid,
        &ReadingCompilerPolicy::default(),
    );
    assert!(matches!(
        fallback,
        ReadingDiffOutcome::FullDiffFallback {
            reading_rendered: false,
            full_diff_authoritative: true,
            ..
        }
    ));
}

#[test]
fn structural_chunks_keep_whole_hunks_and_disclose_locality_loss() {
    let patch = "diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -1 +1 @@\n-a\n+b\ndiff --git a/b.rs b/b.rs\n--- a/b.rs\n+++ b/b.rs\n@@ -1 +1 @@\n-c\n+d\n";
    let manifest = manifest(patch);
    let chunks = structural_reading_chunks(&manifest, 2).unwrap();
    assert_eq!(chunks.len(), 2);
    assert!(chunks.iter().all(|chunk| chunk.hunk_ids.len() == 1));
    assert!(
        chunks
            .iter()
            .all(|chunk| chunk.global_move_prepass && chunk.locality_loss_disclosed)
    );
    assert_eq!(
        chunks.iter().map(|chunk| chunk.changed_rows).sum::<u32>(),
        manifest.changed_rows
    );
}

#[test]
fn varied_source_rows_preserve_coordinate_round_trips() {
    for changed in 1..=16_u32 {
        let old = (0..changed)
            .map(|index| format!("-old_{index}\n"))
            .collect::<String>();
        let new = (0..changed)
            .map(|index| format!("+new_{index}\n"))
            .collect::<String>();
        let patch = format!(
            "diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -1,{changed} +1,{changed} @@\n{old}{new}"
        );
        let manifest = manifest(&patch);
        let compiled = compile_reading_diff(
            &patch,
            &manifest,
            plan(&manifest),
            &ReadingCompilerPolicy::default(),
        )
        .unwrap();
        for coordinate in compiled
            .coordinate_map
            .iter()
            .filter(|coordinate| coordinate.kind == CoordinateKind::Source)
        {
            assert_eq!(
                compiled
                    .output
                    .split('\n')
                    .nth((coordinate.output_line - 1) as usize),
                patch
                    .split('\n')
                    .nth((coordinate.original_start_line.unwrap() - 1) as usize),
            );
        }
    }
}
