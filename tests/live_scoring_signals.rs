//! Pure tests for continuous live scoring: signal reduction and classification.

use chrono::{DateTime, Utc};
use hyper_stigmergy::company_os::live_scoring::{
    classify, live_run_signals, live_signals, LiveSignals,
};
use hyper_stigmergy::company_os::run_execution_events::RunExecutionEventRow;
use serde_json::json;
use sqlx::types::Json as SqlxJson;
use uuid::Uuid;

fn ts(seconds: i64) -> DateTime<Utc> {
    DateTime::<Utc>::from_timestamp(1_800_000_000 + seconds, 0).expect("valid timestamp")
}

fn event(seq: i64, event_type: &str) -> RunExecutionEventRow {
    RunExecutionEventRow {
        id: Uuid::from_u128(seq as u128),
        run_id: Uuid::from_u128(7),
        event_seq: seq,
        event_type: event_type.to_string(),
        phase: None,
        ts: ts(seq),
        lane: None,
        backend: None,
        model: None,
        provider: None,
        requested_model: None,
        effective_model: None,
        model_source: None,
        host_model_binding: None,
        prompt_tokens: None,
        completion_tokens: None,
        total_tokens: None,
        cost_usd: None,
        tool_name: None,
        duration_ms: None,
        error_code: None,
        fallback_reason: None,
        payload: SqlxJson(json!({})),
        workflow_frame_id: None,
        workflow_definition_version_id: None,
        workflow_node_id: None,
        workflow_attempt: None,
    }
}

#[test]
fn native_worker_chat_and_tool_counts_with_typed_usage() {
    let mut call = event(1, "model_call_completed");
    call.prompt_tokens = Some(1000);
    call.completion_tokens = Some(200);
    let mut tool = event(2, "tool_start");
    tool.tool_name = Some("validate-delivery".into());
    let mut receipt = event(3, "tool_complete");
    receipt.tool_name = tool.tool_name.clone();
    let signals = live_signals("success", &[call, tool, receipt]);
    assert_eq!(signals.chat_calls, 1);
    assert_eq!(signals.tool_calls, 1);
    assert_eq!(signals.total_tokens, Some(1200));
    assert_eq!(classify(&signals, 200_000).state, "pass");
}

#[test]
fn desktop_turn_summary_supplies_tools_and_usage() {
    let summary = json!({"mcp_tools": ["company-os:company_os_why"], "mcp_tool_count": 1, "usage": {"input_tokens": 900, "output_tokens": 100}}).to_string();
    let mut turn = event(1, "runtime_turn_completed");
    turn.payload = SqlxJson(json!({"outcome": "completed", "summary": summary}));
    let signals = live_signals("success", &[turn]);
    assert_eq!(signals.chat_calls, 1);
    assert_eq!(
        signals.tool_calls, 1,
        "tool names inside the summary string count"
    );
    assert_eq!(signals.total_tokens, Some(1000));
    assert_eq!(classify(&signals, 200_000).state, "needs_review");
}

#[test]
fn chat_without_tool_is_needs_review_not_fail() {
    let turn = event(1, "runtime_turn_completed");
    let signals = live_signals("success", &[turn]);
    let verdict = classify(&signals, 200_000);
    assert_eq!(verdict.state, "needs_review");
    assert_eq!(verdict.failure_tags, vec!["chat_without_tool"]);
}

#[test]
fn error_and_budget_breach_fail_and_dominate_review() {
    let mut call = event(1, "model_call_completed");
    call.total_tokens = Some(250_000);
    let signals = live_signals("error", &[call]);
    let verdict = classify(&signals, 200_000);
    assert_eq!(verdict.state, "fail");
    assert_eq!(
        verdict.failure_tags,
        vec!["run_error", "tokens_over_budget"]
    );
    let cancelled = classify(
        &LiveSignals {
            status: "cancelled".into(),
            ..Default::default()
        },
        1,
    );
    assert_eq!(cancelled.state, "fail");
}

#[test]
fn terminal_receipt_usage_is_the_run_total_when_calls_carry_none() {
    let mut done = event(3, "execution_complete");
    done.payload = SqlxJson(json!({"usage": {"prompt_tokens": 400, "completion_tokens": 50}}));
    let signals = live_signals(
        "success",
        &[
            event(1, "model_call_completed"),
            event(2, "tool_start"),
            done,
        ],
    );
    assert_eq!(signals.total_tokens, Some(450));
    assert_eq!(signals.error_code, None);
    let mut failed = event(4, "execution_error");
    failed.error_code = Some("worker_timeout".into());
    let signals = live_signals("error", &[failed]);
    assert_eq!(signals.error_code.as_deref(), Some("worker_timeout"));
    assert_eq!(signals.chat_calls, 0);
    assert_eq!(classify(&signals, 10).state, "fail");
}

#[test]
fn empty_or_unrelated_events_do_not_prove_work() {
    for events in [vec![], vec![event(1, "state_change")]] {
        let signals = live_signals("success", &events);
        assert_eq!(classify(&signals, 10).state, "needs_review");
    }
}

#[test]
fn unfinished_and_mismatched_tools_are_not_success() {
    let mut start = event(1, "tool_start");
    start.payload = SqlxJson(json!({"call_id":"a"}));
    let mut events = vec![start];
    let mut wrong = event(2, "tool_complete");
    wrong.payload = SqlxJson(json!({"call_id":"b"}));
    assert_eq!(
        classify(&live_signals("success", &events), 10).state,
        "needs_review"
    );
    events.push(wrong);
    assert_eq!(
        classify(&live_signals("success", &events), 10).state,
        "needs_review"
    );
}

#[test]
fn explicit_failure_overrides_success_status() {
    for kind in [
        "runtime_turn_failed",
        "tool_error",
        "execution_error",
        "model_call_failed",
        "dispatch_refused",
    ] {
        let mut receipt = event(1, kind);
        receipt.payload = SqlxJson(json!({"receipt":{"tool_calls":["company_os_why"]}}));
        let verdict = classify(&live_signals("success", &[receipt]), 10);
        assert_eq!(verdict.state, "fail", "{kind}");
    }
}

#[test]
fn negative_tool_result_cannot_attest_completion() {
    let mut start = event(1, "tool_start");
    start.tool_name = Some("validate-delivery".into());
    let mut receipt = event(2, "tool_complete");
    receipt.tool_name = start.tool_name.clone();
    receipt.payload = SqlxJson(json!({"success":false}));
    assert_eq!(
        classify(&live_signals("success", &[start, receipt]), 10).state,
        "fail"
    );
}

#[test]
fn desktop_tool_use_requires_settled_task_and_respects_human_feedback() {
    let mut turn = event(1, "runtime_turn_completed");
    turn.payload = SqlxJson(json!({"receipt": {"tool_calls": ["company_os_why"]}}));
    let mut signals = live_signals("success", &[turn]);
    assert_eq!(
        classify(&signals, 100).failure_tags,
        vec!["unverified_task_completion"]
    );
    signals.terminal_receipt_id = Some(Uuid::from_u128(9));
    assert_eq!(classify(&signals, 100).state, "pass");
    signals.correction = true;
    assert_eq!(classify(&signals, 100).state, "needs_review");
    signals.blocker = true;
    assert_eq!(classify(&signals, 100).state, "fail");
}

#[test]
fn desktop_origin_requires_a_completed_turn_even_with_paired_tools_and_settlement() {
    let mut start = event(1, "tool_start");
    start.tool_name = Some("company_os_health".into());
    let mut finish = event(2, "tool_complete");
    finish.tool_name = start.tool_name.clone();
    let events = [start, finish, event(3, "runtime_turn_completed")];
    let control = live_run_signals("worker", "success", &events[..2]);
    assert_eq!(classify(&control, 100).state, "pass");
    for slice in [&events[..2], &events[..]] {
        let mut signals = live_run_signals("zeron-desktop", "success", slice);
        assert_eq!(classify(&signals, 100).state, "needs_review");
        signals.terminal_receipt_id = Some(Uuid::from_u128(9));
        let expected = if slice.len() == 3 {
            "pass"
        } else {
            "needs_review"
        };
        assert_eq!(classify(&signals, 100).state, expected);
    }
}
