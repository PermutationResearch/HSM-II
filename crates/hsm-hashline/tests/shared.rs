//! Public behavior of retained versions and their borrowed line views.
use hsm_hashline::{
    apply_edit, apply_edit_shared, take_snapshot, EditOp, EditPolicy, EditRequest, HashlineError,
    SharedSnapshot, SnapshotPolicy,
};

fn snapshot(bytes: &[u8]) -> SharedSnapshot {
    SharedSnapshot::new("f", bytes, 7, "lease", &SnapshotPolicy::default()).unwrap()
}

fn request(base: &SharedSnapshot, ops: Vec<EditOp>) -> EditRequest {
    EditRequest {
        path: "f".into(),
        expected_file_digest: base.file_digest().into(),
        expected_generation: 7,
        fence: "lease".into(),
        ops,
    }
}

#[test]
fn shared_text_survives_anchor_growth_and_shrinkage() {
    let text = "line 157\n".repeat(128);
    let original = snapshot(text.as_bytes());
    let frozen = original.clone();
    let append = request(
        &original,
        vec![EditOp::Append {
            lines: vec!["line 5504".into()],
        }],
    );
    let policy = EditPolicy::default();
    let (result, extended) =
        apply_edit_shared(&original, text.as_bytes(), 7, "lease", &append, &policy).unwrap();
    drop(original);
    // These two distinct contents collide on the first three digest bytes.
    let (old_text, old_anchor) = frozen.line(1).unwrap();
    let (new_text, new_anchor) = extended.line(1).unwrap();
    assert!(
        std::ptr::eq(old_text, new_text),
        "untouched text should remain shared"
    );
    assert_eq!(old_anchor.anchor, "51a0");
    assert_eq!(new_anchor.anchor, "51a0e263");
    let last = extended.line(129).unwrap().1;
    let delete = request(
        &extended,
        vec![EditOp::DeleteRange {
            start: last.clone(),
            end: last,
        }],
    );
    let (_, restored) =
        apply_edit_shared(&extended, &result.new_bytes, 7, "lease", &delete, &policy).unwrap();
    assert_eq!(restored.to_snapshot(), frozen.to_snapshot());
    assert_eq!(extended.line(129).unwrap().0, "line 5504");
}

#[test]
fn shifted_suffix_keeps_its_text_and_gets_new_numbers() {
    let text = (0..257).map(|i| format!("行 {i}\r\n")).collect::<String>();
    let base = snapshot(text.as_bytes());
    let at = base.line(2).unwrap().1;
    let insert = request(
        &base,
        vec![EditOp::InsertBefore {
            at,
            lines: vec!["雪".into()],
        }],
    );
    let (result, next) = apply_edit_shared(
        &base,
        text.as_bytes(),
        7,
        "lease",
        &insert,
        &EditPolicy::default(),
    )
    .unwrap();
    let (tail, anchor) = next.line(258).unwrap();
    assert!(std::ptr::eq(base.line(257).unwrap().0, tail));
    assert_eq!(anchor.line, 258);
    assert_eq!(next.to_snapshot(), snapshot_of_bytes(&result.new_bytes));
    assert!(next.line(0).is_none());
    assert!(next.line(259).is_none());
}

fn snapshot_of_bytes(bytes: &[u8]) -> hsm_hashline::Snapshot {
    take_snapshot("f", bytes, 7, "lease", &SnapshotPolicy::default()).unwrap()
}

#[test]
fn shared_history_does_not_authorize_stale_requests() {
    let bytes = b"current\n";
    let base = snapshot(bytes);
    let edit = request(
        &base,
        vec![EditOp::Append {
            lines: vec!["extra".into()],
        }],
    );
    let policy = EditPolicy::default();
    for (current, generation, fence) in [
        (bytes.as_slice(), 8, "lease"),
        (bytes.as_slice(), 7, "other"),
        (b"changed\n".as_slice(), 7, "lease"),
    ] {
        let err = apply_edit(current, generation, fence, &edit, &policy).unwrap_err();
        assert_eq!(
            apply_edit_shared(&base, current, generation, fence, &edit, &policy).unwrap_err(),
            err
        );
    }
}

#[test]
fn output_limits_apply_before_sharing() {
    let base = snapshot(b"");
    let edit = request(
        &base,
        vec![EditOp::Append {
            lines: vec!["a".into(), "b".into()],
        }],
    );
    let mut policy = EditPolicy::default();
    policy.snapshot.max_lines = 1;
    assert_eq!(
        apply_edit_shared(&base, b"", 7, "lease", &edit, &policy).unwrap_err(),
        HashlineError::TooLarge {
            what: "file lines",
            actual: 2,
            limit: 1
        }
    );
}

#[test]
fn old_storage_cannot_override_current_text_or_newlines() {
    let old = snapshot(b"prior\n");
    let bytes = b"current\r\n";
    let edit = request(
        &snapshot(bytes),
        vec![EditOp::Append {
            lines: vec!["tail".into()],
        }],
    );
    let (result, next) =
        apply_edit_shared(&old, bytes, 7, "lease", &edit, &EditPolicy::default()).unwrap();
    assert_eq!(result.new_bytes, b"current\r\ntail\r\n");
    assert_eq!(next.to_snapshot(), snapshot_of_bytes(&result.new_bytes));
    assert_eq!(old.line(1).unwrap().0, "prior");
}
