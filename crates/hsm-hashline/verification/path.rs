//! Bounded proofs against the production hashline library.

#![cfg(kani)]

use hsm_hashline::{apply_edit, EditOp, EditPolicy, EditRequest, HashlineError};

#[kani::proof]
#[kani::unwind(4)]
fn nul_paths_are_rejected() {
    let bytes = [kani::any::<u8>(), 0, kani::any::<u8>()];
    if let Ok(path) = std::str::from_utf8(&bytes) {
        assert!(hsm_hashline::validate_path(path).is_err());
    }
}

fn request(generation: u64) -> EditRequest {
    EditRequest {
        path: "f".into(),
        expected_file_digest: String::new(),
        expected_generation: generation,
        fence: "old".into(),
        // Deliberately invalid payload: authority must be checked before edit validation.
        ops: vec![EditOp::Append { lines: Vec::new() }],
    }
}

#[kani::proof]
#[kani::unwind(4)]
fn generation_drift_is_rejected_before_content_or_operations() {
    let expected: u64 = kani::any();
    let current: u64 = kani::any();
    kani::assume(expected != current);
    let bytes: [u8; 2] = kani::any();
    let result = apply_edit(
        &bytes,
        current,
        "old",
        &request(expected),
        &EditPolicy::default(),
    );
    assert!(
        matches!(result, Err(HashlineError::GenerationDrift { expected: e, actual: a })
        if e == expected && a == current)
    );
}

#[kani::proof]
#[kani::unwind(4)]
fn a_successor_fence_rejects_the_old_holder_before_content_or_operations() {
    let generation: u64 = kani::any();
    let bytes: [u8; 2] = kani::any();
    let result = apply_edit(
        &bytes,
        generation,
        "new",
        &request(generation),
        &EditPolicy::default(),
    );
    assert!(matches!(result, Err(HashlineError::FenceMismatch)));
}

#[kani::proof]
#[kani::unwind(4)]
fn empty_or_over_budget_requests_reject_before_authority_checks() {
    let empty: bool = kani::any();
    let mut request = request(kani::any());
    if empty {
        request.ops.clear();
    }
    let policy = EditPolicy {
        max_ops: 0,
        ..EditPolicy::default()
    };
    let bytes: [u8; 2] = kani::any();
    let result = apply_edit(&bytes, kani::any(), "new", &request, &policy);
    if empty {
        assert!(matches!(result, Err(HashlineError::EmptyRequest)));
    } else {
        assert!(matches!(
            result,
            Err(HashlineError::TooLarge {
                what: "edit ops",
                actual: 1,
                limit: 0
            })
        ));
    }
}
