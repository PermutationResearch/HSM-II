//! Generated checks of the public editing contract, including Unicode and EOF handling.

use hsm_hashline::{
    apply_edit, take_snapshot, AnchorRef, EditOp, EditPolicy, EditRequest, HashlineError, Snapshot,
    SnapshotPolicy,
};
use proptest::prelude::*;

fn line() -> impl Strategy<Value = String> {
    // Nonempty lines keep an unterminated final line addressable in the snapshot.
    "[^\\r\\n]{1,32}"
}

fn document(lines: &[String], crlf: bool, trailing: bool) -> Vec<u8> {
    let separator = if crlf { "\r\n" } else { "\n" };
    let mut text = lines.join(separator);
    if trailing && !lines.is_empty() {
        text.push_str(separator);
    }
    text.into_bytes()
}

fn snapshot(bytes: &[u8], generation: u64) -> Snapshot {
    take_snapshot(
        "src/example.rs",
        bytes,
        generation,
        "lease",
        &SnapshotPolicy::default(),
    )
    .expect("generated document fits the snapshot limits")
}

fn request(snapshot: &Snapshot, op: EditOp) -> EditRequest {
    EditRequest {
        path: snapshot.path.clone(),
        expected_file_digest: snapshot.file_digest.clone(),
        expected_generation: snapshot.generation,
        fence: snapshot.fence.clone(),
        ops: vec![op],
    }
}

proptest! {
    #[test]
    fn a_fabricated_anchor_cannot_authorize_a_replacement(
        lines in prop::collection::vec(line(), 1..20), index in any::<usize>(),
        replacement in line(),
    ) {
        let bytes = document(&lines, false, true);
        let snapshot = snapshot(&bytes, 7);
        let entry = &snapshot.lines[index % lines.len()];
        // Hash anchors contain only hexadecimal digits, so this never matches.
        let anchor = AnchorRef { line: entry.number, anchor: format!("z{}", entry.anchor) };
        let req = request(&snapshot, EditOp::ReplaceRange {
            start: anchor.clone(), end: anchor, lines: vec![replacement],
        });
        let result = apply_edit(&bytes, 7, "lease", &req, &EditPolicy::default());
        prop_assert!(matches!(result, Err(HashlineError::AnchorMismatch { line, .. })
            if line == entry.number), "fabricated anchor must fail: {result:?}");
    }

    #[test]
    fn overlapping_replacements_reject_the_entire_request(
        lines in prop::collection::vec(line(), 1..20), index in any::<usize>(),
        replacements in prop::array::uniform2(line()),
    ) {
        let bytes = document(&lines, false, true);
        let snapshot = snapshot(&bytes, 7);
        let entry = &snapshot.lines[index % lines.len()];
        let anchor = AnchorRef { line: entry.number, anchor: entry.anchor.clone() };
        let mut req = request(&snapshot, EditOp::ReplaceRange {
            start: anchor.clone(), end: anchor.clone(), lines: vec![replacements[0].clone()],
        });
        req.ops.push(EditOp::ReplaceRange {
            start: anchor.clone(), end: anchor, lines: vec![replacements[1].clone()],
        });
        let result = apply_edit(&bytes, 7, "lease", &req, &EditPolicy::default());
        prop_assert!(matches!(result, Err(HashlineError::OverlappingOps { .. })),
            "ambiguous edits must return no changed bytes: {result:?}");
    }

    #[test]
    fn a_successor_lease_fence_rejects_the_previous_holder(text in ".{0,256}", generation in any::<u64>()) {
        let snapshot = snapshot(text.as_bytes(), generation);
        let req = request(&snapshot, EditOp::Append { lines: vec!["new".into()] });
        let result = apply_edit(text.as_bytes(), generation, "successor", &req, &EditPolicy::default());
        prop_assert!(matches!(result, Err(HashlineError::FenceMismatch)),
            "the previous holder must not edit through a successor lease: {result:?}");
    }

    #[test]
    fn appending_cannot_exceed_the_result_byte_limit(
        lines in prop::collection::vec(line(), 0..20), addition in line(),
    ) {
        let bytes = document(&lines, false, true);
        let snapshot = snapshot(&bytes, 7);
        let req = request(&snapshot, EditOp::Append { lines: vec![addition] });
        let mut policy = EditPolicy::default();
        policy.snapshot.max_bytes = bytes.len();
        let result = apply_edit(&bytes, 7, "lease", &req, &policy);
        prop_assert!(matches!(result, Err(HashlineError::TooLarge { what: "resulting file bytes", actual, limit })
            if actual > limit && limit == bytes.len()), "over-budget edit must fail: {result:?}");
    }

    #[test]
    fn disjoint_edits_have_the_same_result_in_either_request_order(
        mut lines in prop::collection::vec(line(), 2..20),
        first in line(), last in line(), crlf in any::<bool>(), trailing in any::<bool>(),
    ) {
        let bytes = document(&lines, crlf, trailing);
        let snapshot = snapshot(&bytes, 7);
        let ops: Vec<EditOp> = [(0, first.clone()), (lines.len() - 1, last.clone())]
            .into_iter().map(|(index, replacement)| {
                let entry = &snapshot.lines[index];
                let anchor = AnchorRef { line: entry.number, anchor: entry.anchor.clone() };
                EditOp::ReplaceRange { start: anchor.clone(), end: anchor, lines: vec![replacement] }
            }).collect();
        let mut req = request(&snapshot, ops[0].clone());
        req.ops = ops;
        let forward = apply_edit(&bytes, 7, "lease", &req, &EditPolicy::default())?;
        req.ops.reverse();
        let reverse = apply_edit(&bytes, 7, "lease", &req, &EditPolicy::default())?;
        let last_index = lines.len() - 1;
        lines[0] = first;
        lines[last_index] = last;
        prop_assert_eq!(&forward.new_bytes, &reverse.new_bytes);
        prop_assert_eq!(forward.new_bytes, document(&lines, crlf, trailing));
    }

    #[test]
    fn replacement_changes_only_the_addressed_line(
        mut lines in prop::collection::vec(line(), 1..20),
        replacement in line(),
        index in any::<usize>(),
        crlf in any::<bool>(),
        trailing in any::<bool>(),
    ) {
        let bytes = document(&lines, crlf, trailing);
        let snapshot = snapshot(&bytes, 7);
        let index = index % lines.len();
        let entry = &snapshot.lines[index];
        let anchor = AnchorRef { line: entry.number, anchor: entry.anchor.clone() };
        let req = request(&snapshot, EditOp::ReplaceRange {
            start: anchor.clone(), end: anchor, lines: vec![replacement.clone()],
        });
        let outcome = apply_edit(&bytes, 7, "lease", &req, &EditPolicy::default())?;
        lines[index] = replacement;
        prop_assert_eq!(outcome.new_bytes, document(&lines, crlf, trailing));
    }

    #[test]
    fn append_keeps_lines_separate_and_preserves_eof(
        mut lines in prop::collection::vec(line(), 0..20),
        additions in prop::collection::vec(line(), 1..8),
        crlf in any::<bool>(),
        trailing in any::<bool>(),
    ) {
        let bytes = document(&lines, crlf, trailing);
        let snapshot = snapshot(&bytes, 7);
        let req = request(&snapshot, EditOp::Append { lines: additions.clone() });
        let outcome = apply_edit(&bytes, 7, "lease", &req, &EditPolicy::default())?;
        // An empty file, or a single unterminated line, has no observed newline style.
        let observed_crlf = crlf && (lines.len() > 1 || (trailing && !lines.is_empty()));
        let expected_trailing = bytes.is_empty() || trailing;
        lines.extend(additions);
        prop_assert_eq!(outcome.new_bytes, document(&lines, observed_crlf, expected_trailing));
    }

    #[test]
    fn changed_content_rejects_the_old_snapshot(text in ".{0,256}") {
        let snapshot = snapshot(text.as_bytes(), 7);
        let req = request(&snapshot, EditOp::Append { lines: vec!["new".into()] });
        let mut changed = text.into_bytes();
        changed.push(b'x');
        let outcome = apply_edit(&changed, 7, "lease", &req, &EditPolicy::default());
        prop_assert!(matches!(outcome, Err(HashlineError::StaleSnapshot { .. })),
            "changed bytes must invalidate the snapshot: {outcome:?}");
    }

    #[test]
    fn changed_generation_rejects_even_identical_content(
        text in ".{0,256}", generation in any::<u64>(),
    ) {
        let snapshot = snapshot(text.as_bytes(), generation);
        let req = request(&snapshot, EditOp::Append { lines: vec!["new".into()] });
        let current = generation.wrapping_add(1);
        let outcome = apply_edit(text.as_bytes(), current, "lease", &req, &EditPolicy::default());
        prop_assert!(matches!(outcome,
            Err(HashlineError::GenerationDrift { expected, actual })
                if expected == generation && actual == current),
            "a different generation must reject identical content: {outcome:?}");
    }
}
