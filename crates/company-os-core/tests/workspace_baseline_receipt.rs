//! Public receipt construction/parsing behavior; no runtime or filesystem claims.
use company_os_core::workspace_security::{
    WorkspaceBaselineObservations, WorkspaceBaselineReceiptV1, WORKSPACE_BASELINE_DIAGNOSTIC_KIND,
    WORKSPACE_BASELINE_RECEIPT_SCHEMA,
};
use serde_json::{json, Value};
use uuid::Uuid;

fn observations() -> WorkspaceBaselineObservations {
    let id = |value| Uuid::from_u128(value);
    let digest = |hex: char| format!("sha256:{}", hex.to_string().repeat(64));
    WorkspaceBaselineObservations {
        company_id: id(1),
        task_id: id(2),
        run_id: id(3),
        dispatch_generation: id(5),
        call_id: id(4),
        fixture_sha256: digest('a'),
        profile_sha256: digest('b'),
        executable_sha256: digest('c'),
        source_tree_before_sha256: digest('d'),
        source_tree_after_sha256: digest('d'),
        staged_output_sha256: digest('e'),
        expected_output_sha256: digest('e'),
        publication_errno: 1,
        exit_code: 0,
        cleanup_confirmed: true,
        network_denied: true,
    }
}

fn valid_wire() -> Value {
    serde_json::to_value(WorkspaceBaselineReceiptV1::new(observations()).unwrap()).unwrap()
}

#[test]
fn completed_fixed_fixture_round_trips_with_exact_scope_and_observations() {
    for publication_errno in [1, 13] {
        let observed = WorkspaceBaselineObservations {
            publication_errno,
            ..observations()
        };
        let receipt = WorkspaceBaselineReceiptV1::new(observed.clone()).unwrap();
        let wire = serde_json::to_value(&receipt).unwrap();
        assert_eq!(wire["schema"], WORKSPACE_BASELINE_RECEIPT_SCHEMA);
        assert_eq!(wire["diagnostic_kind"], WORKSPACE_BASELINE_DIAGNOSTIC_KIND);
        assert_eq!(wire["cleanup"], "confirmed");
        assert_eq!(wire["network"], "denied");
        assert_eq!(receipt.publication_errno(), publication_errno);
        assert_eq!(receipt.exit_code(), 0);
        assert_eq!(receipt.fixture_sha256(), observed.fixture_sha256);
        assert_eq!(receipt.profile_sha256(), observed.profile_sha256);
        assert_eq!(receipt.executable_sha256(), observed.executable_sha256);
        assert_eq!(
            receipt.source_tree_before_sha256(),
            observed.source_tree_before_sha256
        );
        assert_eq!(
            receipt.source_tree_after_sha256(),
            observed.source_tree_after_sha256
        );
        assert_eq!(
            receipt.staged_output_sha256(),
            observed.staged_output_sha256
        );
        assert_eq!(
            receipt.expected_output_sha256(),
            observed.expected_output_sha256
        );
        assert!(receipt.matches_scope(
            observed.company_id,
            observed.task_id,
            observed.run_id,
            observed.dispatch_generation,
            observed.call_id
        ));
        let decoded: WorkspaceBaselineReceiptV1 = serde_json::from_value(wire).unwrap();
        assert_eq!(decoded, receipt);
    }
}

#[test]
fn mismatched_or_incomplete_observations_cannot_construct_a_receipt() {
    let cases: Vec<(&str, fn(&mut WorkspaceBaselineObservations))> = vec![
        ("company", |value| value.company_id = Uuid::nil()),
        ("task", |value| value.task_id = Uuid::nil()),
        ("run", |value| value.run_id = Uuid::nil()),
        ("call", |value| value.call_id = Uuid::nil()),
        ("generation nil", |value| {
            value.dispatch_generation = Uuid::nil()
        }),
        ("fixture digest", |value| {
            value.fixture_sha256 = "secret-input".into()
        }),
        ("profile digest", |value| {
            value.profile_sha256 = "sha256:BAD".into()
        }),
        ("executable digest", |value| {
            value.executable_sha256.push('\n')
        }),
        ("source changed", |value| {
            value.source_tree_after_sha256 = format!("sha256:{}", "f".repeat(64))
        }),
        ("output changed", |value| {
            value.staged_output_sha256 = format!("sha256:{}", "f".repeat(64))
        }),
        ("publication not attempted", |value| {
            value.publication_errno = 0
        }),
        ("publication inconclusive", |value| {
            value.publication_errno = 2
        }),
        ("fixture failed", |value| value.exit_code = 1),
        ("cleanup unconfirmed", |value| {
            value.cleanup_confirmed = false
        }),
        ("network unconfirmed", |value| value.network_denied = false),
    ];
    for (name, alter) in cases {
        let mut value = observations();
        alter(&mut value);
        let error = WorkspaceBaselineReceiptV1::new(value).expect_err(name);
        assert!(
            !error.to_string().contains("secret-input"),
            "input must not enter rejection text"
        );
    }
}

#[test]
fn wire_input_is_closed_and_uses_the_same_observation_validation() {
    let cases = [
        ("argv", json!(["unapproved"])),
        (
            "schema",
            json!("hsm.company_os.workspace_baseline_receipt.v2"),
        ),
        ("diagnostic_kind", json!("hsm_native_worker")),
        ("cleanup", json!("requested")),
        ("network", json!("allowed")),
        ("company_id", json!("00000000-0000-0000-0000-000000000000")),
        ("task_id", json!("00000000-0000-0000-0000-00000000000A")),
        ("run_id", json!("unscoped")),
        ("call_id", json!("{00000000-0000-0000-0000-000000000004}")),
        ("dispatch_generation", json!(0)),
        (
            "dispatch_generation",
            json!("00000000-0000-0000-0000-000000000000"),
        ),
        (
            "dispatch_generation",
            json!("00000000-0000-0000-0000-00000000000A"),
        ),
        (
            "source_tree_after_sha256",
            json!(format!("sha256:{}", "f".repeat(64))),
        ),
        (
            "expected_output_sha256",
            json!(format!("sha256:{}", "f".repeat(64))),
        ),
        ("publication_errno", json!(110)),
        ("exit_code", json!(-9)),
    ];
    for (key, value) in cases {
        let mut wire = valid_wire();
        wire[key] = value;
        assert!(
            serde_json::from_value::<WorkspaceBaselineReceiptV1>(wire).is_err(),
            "must reject {key}"
        );
    }
    for key in ["cleanup", "network", "profile_sha256", "call_id"] {
        let mut wire = valid_wire();
        wire.as_object_mut().unwrap().remove(key);
        assert!(
            serde_json::from_value::<WorkspaceBaselineReceiptV1>(wire).is_err(),
            "must require {key}"
        );
    }
}

#[test]
fn all_scope_components_are_bound_to_the_canonical_lease_generation() {
    let observed = observations();
    let receipt = WorkspaceBaselineReceiptV1::new(observed.clone()).unwrap();
    assert!(receipt.matches_scope(
        observed.company_id,
        observed.task_id,
        observed.run_id,
        observed.dispatch_generation,
        observed.call_id
    ));
    let another = Uuid::from_u128(99);
    for scope in [
        (
            another,
            observed.task_id,
            observed.run_id,
            observed.dispatch_generation,
            observed.call_id,
        ),
        (
            observed.company_id,
            another,
            observed.run_id,
            observed.dispatch_generation,
            observed.call_id,
        ),
        (
            observed.company_id,
            observed.task_id,
            another,
            observed.dispatch_generation,
            observed.call_id,
        ),
        (
            observed.company_id,
            observed.task_id,
            observed.run_id,
            another,
            observed.call_id,
        ),
        (
            observed.company_id,
            observed.task_id,
            observed.run_id,
            observed.dispatch_generation,
            another,
        ),
    ] {
        assert!(!receipt.matches_scope(scope.0, scope.1, scope.2, scope.3, scope.4));
    }
}
