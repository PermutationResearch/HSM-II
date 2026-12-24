use company_os_run_diagnostics::{classify_blocker, classify_failure};
use serde_json::json;

#[test]
fn unreported_host_reason_is_not_a_diagnosis() {
    let meta =
        json!({"failure":{"code":"host_reason_unreported"},"policy_version":"v1","schema":"run"});
    assert_eq!(classify_failure("error", None, Some(&meta)), None);
}

#[test]
fn explicit_logic_errors_still_identify_reasoning_failures() {
    let meta = json!({"failure":{"code":"host_reason_unreported"}});
    assert_eq!(
        classify_failure("error", Some("Logic error"), Some(&meta))
            .unwrap()
            .0,
        "reasoning_error"
    );
}

#[test]
fn successful_turn_with_a_previous_error_in_metadata_is_not_a_failure() {
    assert!(
        classify_failure("success", None, Some(&json!({"error": "previous timeout"}))).is_none()
    );
}

#[test]
fn the_hosts_failure_detail_is_read() {
    // The shape `company_os_core::run_failure::RunFailure::to_meta` writes.
    let meta = json!({"failure": {
        "schema": "hsm.agent_run_failure.v1",
        "code": "acp.session_ended",
        "detail": "No API key found for anthropic",
        "reported_by": "host",
    }});
    let (class, _, evidence) =
        classify_failure("error", Some("desktop ACP session ended"), Some(&meta)).unwrap();
    assert_eq!(class, "tool_runtime");
    assert_eq!(evidence["reason_code"], "provider_key_missing");
}

#[test]
fn a_persons_blocker_is_recorded_when_the_host_gave_no_reason() {
    let meta = json!({"failure": {"code": "host_reason_unreported"}});
    let (class, _, _) = classify_blocker(Some("blocker feedback: redo this"), Some(&meta))
        .expect("a blocker is an explicit verdict");
    assert_eq!(class, "instruction_gap");
}
