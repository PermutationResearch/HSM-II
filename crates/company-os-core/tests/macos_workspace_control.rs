//! Native control contracts through public parsing and assessment seams only.
use company_os_core::workspace_security::{
    assess_macos_sync, AuthenticatedMacosAcknowledgement, MacosDesiredPolicyV1, MacosObservation,
    MacosObservationGapReason, MacosSecurityObservationV1, MacosSyncAcknowledgementV1,
    MacosSyncStatus, WorkspaceBaselineObservations, WorkspaceBaselineReceiptV1,
};
use serde_json::{json, Value};
use uuid::Uuid;

fn id(value: u128) -> String {
    Uuid::from_u128(value).to_string()
}

fn digest(hex: char) -> String {
    format!("sha256:{}", hex.to_string().repeat(64))
}

fn policy_wire() -> Value {
    json!({
        "schema":"company_os.macos_workspace_desired_policy.v1",
        "scope":{"company_id":id(1),"workspace_id":id(2),"host_id":id(3)},
        "revision_id":id(4), "allowed_https_hosts":["pypi.org","github.com"],
        "https_port":443,
        "pins":{"artifact_sha256":digest('a'),"profile_sha256":digest('b'),"proxy_sha256":digest('c')}
    })
}

fn policy() -> MacosDesiredPolicyV1 {
    serde_json::from_value(policy_wire()).unwrap()
}

fn acknowledgement_wire(desired: &MacosDesiredPolicyV1) -> Value {
    let wire = serde_json::to_value(desired).unwrap();
    json!({
        "schema":"company_os.macos_workspace_sync_ack.v1", "scope":wire["scope"],
        "revision_id":wire["revision_id"], "policy_sha256":desired.digest().unwrap(),
        "pins":wire["pins"],"reported_at_ms":100_000
    })
}

fn authenticated(wire: Value, desired: &MacosDesiredPolicyV1) -> AuthenticatedMacosAcknowledgement {
    AuthenticatedMacosAcknowledgement::from_authenticated_host(
        serde_json::from_value(wire).unwrap(),
        desired.scope(),
        100_100,
    )
    .unwrap()
}

fn gap_wire() -> Value {
    json!({
        "schema":"company_os.macos_workspace_security_observation.v1", "event_id":id(7),
        "scope":policy_wire()["scope"],"observed_at_ms":100_000,
        "observation":{"kind":"observation_gap","reason":"awaiting_authenticated_host"}
    })
}

#[test]
fn desired_configuration_round_trips_and_hashes_host_sets_deterministically() {
    let desired = policy();
    let mut reordered = policy_wire();
    reordered["allowed_https_hosts"] = json!(["github.com", "pypi.org"]);
    let reordered: MacosDesiredPolicyV1 = serde_json::from_value(reordered).unwrap();
    assert_eq!(desired.digest().unwrap(), reordered.digest().unwrap());
    assert_eq!(desired.scope().company_id.as_uuid(), Uuid::from_u128(1));
    assert_eq!(desired.revision_id().as_uuid(), Uuid::from_u128(4));
    assert_eq!(desired.allowed_https_hosts().len(), 2);
    let encoded = serde_json::to_value(&desired).unwrap();
    assert_eq!(
        serde_json::from_value::<MacosDesiredPolicyV1>(encoded).unwrap(),
        desired
    );
    let mut changed = policy_wire();
    changed["pins"]["proxy_sha256"] = json!(digest('d'));
    let changed: MacosDesiredPolicyV1 = serde_json::from_value(changed).unwrap();
    assert_ne!(desired.digest().unwrap(), changed.digest().unwrap());
}

#[test]
fn desired_configuration_rejects_invalid_hosts_scope_pins_and_execution_fields() {
    let cases = [
        ("/https_port", json!(80)),
        ("/scope/company_id", json!(id(0))),
        ("/scope/workspace_id", json!("not-a-uuid")),
        ("/scope/host_id", json!(id(0))),
        ("/revision_id", json!(id(0))),
        ("/pins/artifact_sha256", json!("not-a-digest")),
        ("/pins/profile_sha256", json!("sha256:ABC")),
        ("/allowed_https_hosts", json!([])),
        ("/allowed_https_hosts", json!(["github.com", "github.com"])),
        ("/allowed_https_hosts", json!(["*.github.com"])),
        ("/allowed_https_hosts", json!(["127.0.0.1"])),
        (
            "/allowed_https_hosts",
            json!(["https://github.com/private?token=secret"]),
        ),
        ("/allowed_https_hosts", json!(vec!["github.com"; 65])),
    ];
    for (pointer, value) in cases {
        let mut wire = policy_wire();
        *wire.pointer_mut(pointer).unwrap() = value;
        assert!(
            serde_json::from_value::<MacosDesiredPolicyV1>(wire).is_err(),
            "accepted {pointer}"
        );
    }
    for (pointer, key) in [
        ("", "activate"),
        ("", "grant"),
        ("", "container_id"),
        ("/scope", "pid"),
        ("/pins", "environment"),
    ] {
        let mut wire = policy_wire();
        wire.pointer_mut(pointer)
            .unwrap()
            .as_object_mut()
            .unwrap()
            .insert(key.into(), json!("secret"));
        assert!(
            serde_json::from_value::<MacosDesiredPolicyV1>(wire).is_err(),
            "accepted {key}"
        );
    }
}

#[test]
fn missing_authenticated_report_is_disconnected_and_unknown_pins_cannot_match() {
    assert_eq!(
        assess_macos_sync(&policy(), None, 100_100).unwrap(),
        MacosSyncStatus::NotConnected
    );
    for pin in ["profile_sha256", "proxy_sha256"] {
        let mut wire = policy_wire();
        wire["pins"][pin] = Value::Null;
        let desired: MacosDesiredPolicyV1 = serde_json::from_value(wire).unwrap();
        assert!(serde_json::to_value(&desired).unwrap()["pins"][pin].is_null());
        let report = authenticated(acknowledgement_wire(&desired), &desired);
        assert_eq!(
            assess_macos_sync(&desired, Some(&report), 100_100).unwrap(),
            MacosSyncStatus::Mismatch,
            "unknown {pin}"
        );
    }
}

#[test]
fn recent_matching_acknowledgement_reports_only_until_freshness_expires() {
    let desired = policy();
    let report = authenticated(acknowledgement_wire(&desired), &desired);
    assert_eq!(
        serde_json::to_value(assess_macos_sync(&desired, Some(&report), 115_000).unwrap()).unwrap(),
        json!("reported")
    );
    assert_eq!(
        assess_macos_sync(&desired, Some(&report), 115_001).unwrap(),
        MacosSyncStatus::Stale
    );
    assert!(assess_macos_sync(&desired, Some(&report), 100_099).is_err());
    assert!(assess_macos_sync(&desired, None, 0).is_err());
}

#[test]
fn acknowledgement_binding_refuses_impersonation_and_future_report_times() {
    let desired = policy();
    for pointer in ["/scope/company_id", "/scope/workspace_id", "/scope/host_id"] {
        let mut wire = acknowledgement_wire(&desired);
        *wire.pointer_mut(pointer).unwrap() = json!(id(99));
        let report = serde_json::from_value::<MacosSyncAcknowledgementV1>(wire).unwrap();
        assert!(
            AuthenticatedMacosAcknowledgement::from_authenticated_host(
                report,
                desired.scope(),
                100_100
            )
            .is_err(),
            "accepted {pointer}"
        );
    }
    for time in [0_u64, 100_101, 9_007_199_254_740_992] {
        let mut wire = acknowledgement_wire(&desired);
        wire["reported_at_ms"] = json!(time);
        let result = serde_json::from_value::<MacosSyncAcknowledgementV1>(wire)
            .map_err(|_| ())
            .and_then(|report| {
                AuthenticatedMacosAcknowledgement::from_authenticated_host(
                    report,
                    desired.scope(),
                    100_100,
                )
                .map_err(|_| ())
            });
        assert!(result.is_err(), "accepted reported time {time}");
    }
}

#[test]
fn acknowledgement_must_match_current_revision_scope_digest_and_artifacts() {
    let desired = policy();
    for (pointer, value) in [
        ("/revision_id", json!(id(99))),
        ("/policy_sha256", json!(digest('d'))),
        ("/pins/artifact_sha256", json!(digest('d'))),
        ("/pins/profile_sha256", Value::Null),
        ("/pins/proxy_sha256", json!(digest('d'))),
    ] {
        let mut wire = acknowledgement_wire(&desired);
        *wire.pointer_mut(pointer).unwrap() = value;
        let report = authenticated(wire, &desired);
        assert_eq!(
            assess_macos_sync(&desired, Some(&report), 100_100).unwrap(),
            MacosSyncStatus::Mismatch,
            "accepted {pointer}"
        );
    }
    let report = authenticated(acknowledgement_wire(&desired), &desired);
    let mut wire = policy_wire();
    wire["scope"]["workspace_id"] = json!(id(99));
    let other: MacosDesiredPolicyV1 = serde_json::from_value(wire).unwrap();
    assert_eq!(
        assess_macos_sync(&other, Some(&report), 100_100).unwrap(),
        MacosSyncStatus::Mismatch
    );
    let mut wire = acknowledgement_wire(&desired);
    wire["authenticated"] = json!(true);
    assert!(serde_json::from_value::<MacosSyncAcknowledgementV1>(wire).is_err());
}

#[test]
fn observation_gaps_are_explicit_and_cannot_carry_unbounded_metadata() {
    let gap: MacosSecurityObservationV1 = serde_json::from_value(gap_wire()).unwrap();
    assert_eq!(gap.event_id().as_uuid(), Uuid::from_u128(7));
    assert_eq!(gap.observed_at_ms(), 100_000);
    assert_eq!(gap.scope(), policy().scope());
    assert_eq!(
        gap.observation(),
        &MacosObservation::ObservationGap {
            reason: MacosObservationGapReason::AwaitingAuthenticatedHost
        }
    );
    assert_eq!(
        serde_json::from_value::<MacosSecurityObservationV1>(serde_json::to_value(&gap).unwrap())
            .unwrap(),
        gap
    );
    for (pointer, key) in [
        ("", "metadata"),
        ("/scope", "container_id"),
        ("/observation", "stdout"),
    ] {
        let mut wire = gap_wire();
        wire.pointer_mut(pointer)
            .unwrap()
            .as_object_mut()
            .unwrap()
            .insert(key.into(), json!("secret"));
        assert!(
            serde_json::from_value::<MacosSecurityObservationV1>(wire).is_err(),
            "accepted {key}"
        );
    }
    let mut wire = gap_wire();
    wire["observation"] = json!({"kind":"proxy_allowed","destination":"github.com"});
    assert!(serde_json::from_value::<MacosSecurityObservationV1>(wire).is_err());
}

#[test]
fn server_diagnostic_observations_keep_exact_receipt_scope_and_consistency() {
    let receipt = WorkspaceBaselineReceiptV1::new(WorkspaceBaselineObservations {
        company_id: Uuid::from_u128(1),
        task_id: Uuid::from_u128(10),
        run_id: Uuid::from_u128(11),
        call_id: Uuid::from_u128(12),
        dispatch_generation: Uuid::from_u128(13),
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
    })
    .unwrap();
    let mut wire = gap_wire();
    wire["observation"] = json!({"kind":"server_diagnostic","receipt":receipt});
    let observation: MacosSecurityObservationV1 = serde_json::from_value(wire.clone()).unwrap();
    let MacosObservation::ServerDiagnostic { receipt } = observation.observation() else {
        panic!("diagnostic receipt lost")
    };
    assert!(receipt.matches_scope(
        Uuid::from_u128(1),
        Uuid::from_u128(10),
        Uuid::from_u128(11),
        Uuid::from_u128(13),
        Uuid::from_u128(12)
    ));
    let mut inconsistent = wire.clone();
    inconsistent["observation"]["receipt"]["source_tree_after_sha256"] = json!(digest('f'));
    assert!(serde_json::from_value::<MacosSecurityObservationV1>(inconsistent).is_err());
    wire["scope"]["company_id"] = json!(id(99));
    assert!(serde_json::from_value::<MacosSecurityObservationV1>(wire).is_err());
}
