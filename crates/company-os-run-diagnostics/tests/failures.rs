use company_os_run_diagnostics::classify_failure;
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
