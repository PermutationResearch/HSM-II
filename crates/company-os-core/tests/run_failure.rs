//! A run that ends badly says why, and the same failure always lands on the
//! same papercut.

use company_os_core::run_failure::{
    failure_for_transition, ReportedFailure, Reporter, RunFailure, FAILURE_META_KEY,
    RUN_FAILURE_SCHEMA, UNREPORTED_CODE,
};

fn reported(code: &str, detail: Option<&str>) -> RunFailure {
    RunFailure::reported(&ReportedFailure {
        code: code.into(),
        detail: detail.map(str::to_owned),
    })
    .expect("a valid reported failure")
}

#[test]
fn an_error_without_a_reported_reason_records_that_the_host_gave_none() {
    let failure = failure_for_transition("error", None).expect("an error always has a failure");
    assert_eq!(failure.code, UNREPORTED_CODE);
    assert_eq!(failure.reported_by, Reporter::Server);
    assert_eq!(failure.detail, None);
}

#[test]
fn an_error_keeps_the_reason_the_host_reported() {
    let failure = failure_for_transition(
        "error",
        Some(reported(
            "  ACP.Stop_Refusal ",
            Some("model   refused\nthe turn"),
        )),
    )
    .expect("an error always has a failure");
    assert_eq!(
        failure.code, "acp.stop_refusal",
        "codes are trimmed and lowercased"
    );
    assert_eq!(failure.reported_by, Reporter::Host);
    assert_eq!(failure.detail.as_deref(), Some("model refused the turn"));
}

#[test]
fn a_cancel_is_a_failure_only_when_a_reason_was_given() {
    assert_eq!(
        failure_for_transition("cancelled", None),
        None,
        "an operator's plain cancel is not a failure"
    );
    let failure = failure_for_transition("cancelled", Some(reported("grant_expired", None)))
        .expect("a cancel with a reason is recorded");
    assert_eq!(failure.code, "grant_expired");
}

#[test]
fn success_and_running_never_carry_a_failure() {
    for status in ["success", "running", "waiting"] {
        assert_eq!(
            failure_for_transition(status, Some(reported("anything", None))),
            None,
            "{status} must not record a failure"
        );
    }
}

#[test]
fn malformed_codes_are_refused_and_long_details_are_bounded() {
    for code in [
        "",
        "   ",
        "has space",
        "semi;colon",
        "9starts_with_digit",
        &"x".repeat(65),
    ] {
        assert!(
            RunFailure::reported(&ReportedFailure {
                code: code.into(),
                detail: None,
            })
            .is_err(),
            "{code:?} must be refused"
        );
    }
    let long = reported("tool_runtime", Some(&"é".repeat(2_000)));
    let detail = long.detail.expect("detail kept");
    assert!(
        detail.chars().count() <= 500,
        "detail is bounded to 500 characters"
    );
    assert!(detail.ends_with('…'), "a cut detail says it was cut");
    assert_eq!(
        reported("tool_runtime", Some("   ")).detail,
        None,
        "a blank detail is no detail"
    );
}

#[test]
fn the_meta_patch_names_the_schema_code_detail_and_reporter() {
    let meta = reported("acp.stop_refusal", Some("model refused")).to_meta();
    let failure = &meta[FAILURE_META_KEY];
    assert_eq!(failure["schema"], RUN_FAILURE_SCHEMA);
    assert_eq!(failure["code"], "acp.stop_refusal");
    assert_eq!(failure["detail"], "model refused");
    assert_eq!(failure["reported_by"], "host");

    let unreported = failure_for_transition("error", None).unwrap().to_meta();
    assert_eq!(unreported[FAILURE_META_KEY]["reported_by"], "server");
    assert!(
        unreported[FAILURE_META_KEY].get("detail").is_none(),
        "no detail key when there is no detail"
    );
}

#[test]
fn the_same_failure_on_the_same_lane_is_the_same_papercut() {
    let first =
        reported("acp.stop_refusal", Some("turn 1 refused")).papercut("zeron-desktop", "error");
    let second =
        reported("acp.stop_refusal", Some("turn 9 refused")).papercut("zeron-desktop", "error");
    assert_eq!(
        first.summary, second.summary,
        "the summary is the papercut fingerprint input, so details must not vary it"
    );
    assert_eq!(first.category, second.category);
    assert_eq!(
        second.context.as_deref(),
        Some("turn 9 refused"),
        "the latest detail is context"
    );

    let other_code = reported("tool_runtime", None).papercut("zeron-desktop", "error");
    let other_lane = reported("acp.stop_refusal", None).papercut("companyos-terminal", "error");
    assert_ne!(
        first.summary, other_code.summary,
        "a different reason is a different papercut"
    );
    assert_ne!(
        first.summary, other_lane.summary,
        "a different lane is a different papercut"
    );
    assert!(first.summary.contains("zeron-desktop") && first.summary.contains("acp.stop_refusal"));
}

#[test]
fn papercut_classification_follows_the_terminal_status() {
    let errored = failure_for_transition("error", None)
        .unwrap()
        .papercut("zeron-desktop", "error");
    assert_eq!(errored.category, "broken-tool");
    assert_eq!(errored.severity, "medium");

    let orphaned = RunFailure::server("terminal_settlement_missing", None)
        .papercut("companyos-terminal", "cancelled");
    assert_eq!(orphaned.category, "dead-end");
    assert_eq!(orphaned.severity, "low");

    let long_lane = "l".repeat(1_000);
    assert!(
        errored.summary.chars().count() <= 500
            && RunFailure::server("x", None)
                .papercut(&long_lane, "error")
                .summary
                .chars()
                .count()
                <= 500,
        "papercut summaries stay within the ledger's 500-character limit"
    );
}
