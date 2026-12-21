//! Acceptance-criteria tests for the hashline protocol core (bead hsm-io9):
//! concurrent edits, ABA/swap-back, duplicate lines, forced collisions,
//! Unicode, CRLF/LF preservation, empty files, and fail-closed authority.

use hsm_hashline::{
    apply_edit, apply_edit_for_publish, take_snapshot, AnchorRef, EditOp, EditPolicy, EditRequest,
    HashlineError, NewlineKind, Snapshot, SnapshotPolicy,
};

const GEN: u64 = 7;
const FENCE: &str = "lease-fence-1";

fn snap(bytes: &[u8]) -> Snapshot {
    take_snapshot("src/f.rs", bytes, GEN, FENCE, &SnapshotPolicy::default()).unwrap()
}

fn anchor(snapshot: &Snapshot, line: u32) -> AnchorRef {
    let entry = &snapshot.lines[line as usize - 1];
    AnchorRef {
        line: entry.number,
        anchor: entry.anchor.clone(),
    }
}

fn request(snapshot: &Snapshot, ops: Vec<EditOp>) -> EditRequest {
    EditRequest {
        path: snapshot.path.clone(),
        expected_file_digest: snapshot.file_digest.clone(),
        expected_generation: snapshot.generation,
        fence: snapshot.fence.clone(),
        ops,
    }
}

fn apply(bytes: &[u8], req: &EditRequest) -> Result<Vec<u8>, HashlineError> {
    apply_at(bytes, GEN, FENCE, req)
}

fn apply_at(
    bytes: &[u8],
    generation: u64,
    fence: &str,
    req: &EditRequest,
) -> Result<Vec<u8>, HashlineError> {
    let policy = EditPolicy::default();
    let full = apply_edit(bytes, generation, fence, req, &policy);
    let publish = apply_edit_for_publish(bytes, generation, fence, req, &policy);
    assert_eq!(
        publish.as_ref().map(|out| (&out.new_bytes, &out.proof)),
        full.as_ref().map(|out| (&out.new_bytes, &out.proof)),
        "publication must match the full edit, including rejections"
    );
    publish.map(|outcome| outcome.new_bytes)
}

#[test]
fn publication_enforces_the_result_line_limit_without_building_a_snapshot() {
    let bytes = b"first\n";
    let req = request(
        &snap(bytes),
        vec![EditOp::Append {
            lines: vec!["second".into()],
        }],
    );
    let mut policy = EditPolicy::default();
    policy.snapshot.max_lines = 1;
    let expected = HashlineError::TooLarge {
        what: "file lines",
        actual: 2,
        limit: 1,
    };
    assert_eq!(
        apply_edit_for_publish(bytes, GEN, FENCE, &req, &policy).unwrap_err(),
        expected
    );
    assert_eq!(
        apply_edit(bytes, GEN, FENCE, &req, &policy).unwrap_err(),
        expected
    );
}

#[test]
fn edited_snapshot_recognizes_a_new_crlf_across_the_append_boundary() {
    let bytes = b"first\nsecond\r";
    let req = request(
        &snap(bytes),
        vec![EditOp::Append {
            lines: vec!["third".into()],
        }],
    );
    let result = apply_edit(bytes, GEN, FENCE, &req, &EditPolicy::default()).unwrap();
    assert_eq!(result.new_bytes, b"first\nsecond\r\nthird");
    assert_eq!(result.new_snapshot, snap(&result.new_bytes));
}

#[test]
fn edited_snapshot_omits_an_empty_unterminated_last_line() {
    let bytes = b"first\r\nsecond";
    let req = request(
        &snap(bytes),
        vec![EditOp::Append {
            lines: vec![String::new()],
        }],
    );
    let result = apply_edit(bytes, GEN, FENCE, &req, &EditPolicy::default()).unwrap();
    assert_eq!(result.new_bytes, b"first\r\nsecond\r\n");
    assert_eq!(result.new_snapshot, snap(&result.new_bytes));
    assert_eq!(result.proof.new_line_count, 2);
}

#[test]
fn replace_insert_delete_append_round_trip() {
    let content = b"fn a() {}\nfn b() {}\nfn c() {}\n";
    let snapshot = snap(content);
    let req = request(
        &snapshot,
        vec![
            EditOp::ReplaceRange {
                start: anchor(&snapshot, 2),
                end: anchor(&snapshot, 2),
                lines: vec!["fn b2() { body(); }".into()],
            },
            EditOp::InsertBefore {
                at: anchor(&snapshot, 1),
                lines: vec!["//! module docs".into()],
            },
            EditOp::DeleteRange {
                start: anchor(&snapshot, 3),
                end: anchor(&snapshot, 3),
            },
            EditOp::Append {
                lines: vec!["fn d() {}".into()],
            },
        ],
    );
    let new_bytes = apply(content, &req).unwrap();
    assert_eq!(
        String::from_utf8(new_bytes).unwrap(),
        "//! module docs\nfn a() {}\nfn b2() { body(); }\nfn d() {}\n"
    );
}

#[test]
fn concurrent_edit_from_stale_snapshot_is_rejected_whole() {
    let original = b"one\ntwo\nthree\n";
    let snapshot = snap(original);
    // Writer A lands first.
    let first = request(
        &snapshot,
        vec![EditOp::ReplaceRange {
            start: anchor(&snapshot, 2),
            end: anchor(&snapshot, 2),
            lines: vec!["TWO".into()],
        }],
    );
    let after_first = apply(original, &first).unwrap();
    // Writer B computed against the same (now stale) snapshot.
    let second = request(
        &snapshot,
        vec![EditOp::DeleteRange {
            start: anchor(&snapshot, 3),
            end: anchor(&snapshot, 3),
        }],
    );
    let outcome = apply(&after_first, &second);
    assert!(matches!(outcome, Err(HashlineError::StaleSnapshot { .. })));
    // No partial mutation possible: the rejected apply returned no bytes and
    // the file A produced is untouched.
    assert_eq!(after_first, b"one\nTWO\nthree\n");
}

#[test]
fn aba_swap_back_is_rejected_by_generation_not_content() {
    // Content swapped away and back: digests match again (the ABA hazard),
    // so digest alone would wrongly admit the edit. Generation must gate it.
    let content = b"alpha\nbeta\n";
    let snapshot = snap(content);
    let req = request(
        &snapshot,
        vec![EditOp::ReplaceRange {
            start: anchor(&snapshot, 1),
            end: anchor(&snapshot, 1),
            lines: vec!["ALPHA".into()],
        }],
    );
    // Same bytes, but the workspace generation advanced during the swap.
    let outcome = apply_at(content, GEN + 1, FENCE, &req);
    assert!(matches!(
        outcome,
        Err(HashlineError::GenerationDrift {
            expected: GEN,
            actual
        }) if actual == GEN + 1
    ));
}

#[test]
fn stale_fence_holder_cannot_write_through_a_successor() {
    let content = b"data\n";
    let snapshot = snap(content);
    let req = request(
        &snapshot,
        vec![EditOp::Append {
            lines: vec!["more".into()],
        }],
    );
    let outcome = apply_at(content, GEN, "lease-fence-2", &req);
    assert!(matches!(outcome, Err(HashlineError::FenceMismatch)));
}

#[test]
fn duplicate_lines_edit_exactly_the_addressed_occurrence() {
    let content = b"x = 1\nx = 1\nx = 1\n";
    let snapshot = snap(content);
    // All three lines share an anchor; the line number selects one.
    assert_eq!(snapshot.lines[0].anchor, snapshot.lines[2].anchor);
    let req = request(
        &snapshot,
        vec![EditOp::ReplaceRange {
            start: anchor(&snapshot, 2),
            end: anchor(&snapshot, 2),
            lines: vec!["x = 2".into()],
        }],
    );
    let new_bytes = apply(content, &req).unwrap();
    assert_eq!(new_bytes, b"x = 1\nx = 2\nx = 1\n");
}

#[test]
fn fabricated_anchor_is_rejected_even_with_fresh_digest() {
    let content = b"real\n";
    let snapshot = snap(content);
    let req = request(
        &snapshot,
        vec![EditOp::ReplaceRange {
            start: AnchorRef {
                line: 1,
                anchor: "0000".into(),
            },
            end: AnchorRef {
                line: 1,
                anchor: "0000".into(),
            },
            lines: vec!["evil".into()],
        }],
    );
    assert!(matches!(
        apply(content, &req),
        Err(HashlineError::AnchorMismatch { line: 1, .. })
    ));
}

#[test]
fn out_of_range_anchor_is_missing_not_a_panic() {
    let content = b"only\n";
    let snapshot = snap(content);
    let req = request(
        &snapshot,
        vec![EditOp::DeleteRange {
            start: AnchorRef {
                line: 9,
                anchor: "aaaa".into(),
            },
            end: AnchorRef {
                line: 9,
                anchor: "aaaa".into(),
            },
        }],
    );
    assert!(matches!(
        apply(content, &req),
        Err(HashlineError::MissingAnchor { line: 9, .. })
    ));
}

#[test]
fn overlapping_ops_are_rejected_before_any_apply() {
    let content = b"a\nb\nc\nd\n";
    let snapshot = snap(content);
    let req = request(
        &snapshot,
        vec![
            EditOp::ReplaceRange {
                start: anchor(&snapshot, 1),
                end: anchor(&snapshot, 3),
                lines: vec!["merged".into()],
            },
            EditOp::DeleteRange {
                start: anchor(&snapshot, 2),
                end: anchor(&snapshot, 2),
            },
        ],
    );
    assert!(matches!(
        apply(content, &req),
        Err(HashlineError::OverlappingOps { .. })
    ));
}

#[test]
fn crlf_files_stay_crlf_and_inserted_lines_match() {
    let content = b"one\r\ntwo\r\n";
    let snapshot = snap(content);
    assert_eq!(snapshot.newline, NewlineKind::Crlf);
    let req = request(
        &snapshot,
        vec![EditOp::InsertAfter {
            at: anchor(&snapshot, 1),
            lines: vec!["inserted".into()],
        }],
    );
    let new_bytes = apply(content, &req).unwrap();
    assert_eq!(new_bytes, b"one\r\ninserted\r\ntwo\r\n");
}

#[test]
fn eof_without_newline_is_preserved_through_edits() {
    let content = b"a\nb"; // no trailing newline
    let snapshot = snap(content);
    assert!(!snapshot.trailing_newline);
    let req = request(
        &snapshot,
        vec![EditOp::ReplaceRange {
            start: anchor(&snapshot, 1),
            end: anchor(&snapshot, 1),
            lines: vec!["A".into()],
        }],
    );
    let new_bytes = apply(content, &req).unwrap();
    assert_eq!(new_bytes, b"A\nb");
}

#[test]
fn append_to_unterminated_file_terminates_the_old_last_line() {
    let content = b"a\nb"; // EOF-no-newline preserved for the NEW last line
    let snapshot = snap(content);
    let req = request(
        &snapshot,
        vec![EditOp::Append {
            lines: vec!["c".into()],
        }],
    );
    let new_bytes = apply(content, &req).unwrap();
    assert_eq!(new_bytes, b"a\nb\nc");
}

#[test]
fn empty_file_is_editable_via_append_only() {
    let content = b"";
    let snapshot = snap(content);
    assert!(snapshot.lines.is_empty());
    let req = request(
        &snapshot,
        vec![EditOp::Append {
            lines: vec!["first".into(), "second".into()],
        }],
    );
    let new_bytes = apply(content, &req).unwrap();
    assert_eq!(new_bytes, b"first\nsecond\n");
}

#[test]
fn unicode_content_anchors_and_edits_are_stable() {
    let content = "héllo → wörld\n家族👨‍👩‍👧‍👦line\nplain\n".as_bytes();
    let snapshot = snap(content);
    let req = request(
        &snapshot,
        vec![EditOp::ReplaceRange {
            start: anchor(&snapshot, 2),
            end: anchor(&snapshot, 2),
            lines: vec!["家族 replaced ✓".into()],
        }],
    );
    let new_bytes = apply(content, &req).unwrap();
    assert_eq!(
        String::from_utf8(new_bytes).unwrap(),
        "héllo → wörld\n家族 replaced ✓\nplain\n"
    );
}

#[test]
fn newline_smuggling_in_inserted_lines_is_rejected() {
    let content = b"a\n";
    let snapshot = snap(content);
    for smuggled in ["two\nlines", "cr\rline"] {
        let req = request(
            &snapshot,
            vec![EditOp::Append {
                lines: vec![smuggled.into()],
            }],
        );
        assert!(matches!(
            apply(content, &req),
            Err(HashlineError::NewlineInInsertedLine)
        ));
    }
}

#[test]
fn authority_checks_run_before_anchor_resolution() {
    // A stale caller must learn "stale" — not anchor details that leak
    // information about content it no longer holds a lease over.
    let content = b"secret-current\n";
    let snapshot = snap(b"old-view\n");
    let req = request(
        &snapshot,
        vec![EditOp::DeleteRange {
            start: AnchorRef {
                line: 1,
                anchor: "ffff".into(),
            },
            end: AnchorRef {
                line: 1,
                anchor: "ffff".into(),
            },
        }],
    );
    // Wrong generation AND stale digest AND bogus anchor: generation wins.
    let outcome = apply_at(content, GEN + 3, FENCE, &req);
    assert!(matches!(
        outcome,
        Err(HashlineError::GenerationDrift { .. })
    ));
}

#[test]
fn changed_file_proof_is_bound_to_both_digests() {
    let content = b"before\n";
    let snapshot = snap(content);
    let req = request(
        &snapshot,
        vec![EditOp::ReplaceRange {
            start: anchor(&snapshot, 1),
            end: anchor(&snapshot, 1),
            lines: vec!["after".into()],
        }],
    );
    let outcome = apply_edit(content, GEN, FENCE, &req, &EditPolicy::default()).unwrap();
    assert_eq!(outcome.proof.old_file_digest, snapshot.file_digest);
    assert_eq!(
        outcome.proof.new_file_digest,
        hsm_hashline::file_digest(&outcome.new_bytes)
    );
    assert_eq!(outcome.proof.old_line_count, 1);
    assert_eq!(outcome.proof.new_line_count, 1);
    // The fresh snapshot is immediately usable for a follow-up edit.
    assert_eq!(
        outcome.new_snapshot.file_digest,
        outcome.proof.new_file_digest
    );
}

#[test]
fn adjacent_inserts_at_the_same_point_are_ambiguous_and_rejected() {
    let content = b"a\nb\n";
    let snapshot = snap(content);
    let req = request(
        &snapshot,
        vec![
            EditOp::InsertAfter {
                at: anchor(&snapshot, 1),
                lines: vec!["x".into()],
            },
            EditOp::InsertBefore {
                at: anchor(&snapshot, 2),
                lines: vec!["y".into()],
            },
        ],
    );
    // Both target the gap between lines 1 and 2; their order is unspecified,
    // so the request is ambiguous and must fail closed.
    assert!(matches!(
        apply(content, &req),
        Err(HashlineError::OverlappingOps { .. })
    ));
}

#[test]
fn empty_request_and_empty_insert_are_rejected() {
    let content = b"a\n";
    let snapshot = snap(content);
    let empty = request(&snapshot, vec![]);
    assert!(matches!(
        apply(content, &empty),
        Err(HashlineError::EmptyRequest)
    ));
    let empty_insert = request(&snapshot, vec![EditOp::Append { lines: vec![] }]);
    assert!(matches!(
        apply(content, &empty_insert),
        Err(HashlineError::EmptyInsert)
    ));
}
