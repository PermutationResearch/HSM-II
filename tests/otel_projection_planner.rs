//! Planner tests for the ledger -> OpenTelemetry span projection.
//!
//! Pure: no database, no OTLP endpoint. Exercises the public planner seam
//! that both the background projector and `hsm_otel_ledger_backfill` use.

use chrono::{DateTime, Duration as ChronoDuration, Utc};
use hyper_stigmergy::company_os::otel_projection::{
    parse_turn_summary, plan_run_spans, span_id_for, trace_id_for_run, AttrValue, ProjectedRun,
    SpanPlan, SpanRole, ERROR_MESSAGE_MAX_CHARS, FALLBACK_AGENT_NAME,
};
use hyper_stigmergy::company_os::run_execution_events::RunExecutionEventRow;
use serde_json::json;
use sqlx::types::Json as SqlxJson;
use uuid::Uuid;

fn ts(seconds: i64) -> DateTime<Utc> {
    DateTime::<Utc>::from_timestamp(1_800_000_000 + seconds, 0).expect("valid timestamp")
}

fn run() -> ProjectedRun {
    ProjectedRun {
        id: Uuid::from_u128(0x1111_2222_3333_4444_5555_6666_7777_8888),
        company_id: Uuid::from_u128(7),
        task_id: Some(Uuid::from_u128(9)),
        company_agent_id: Some(Uuid::from_u128(11)),
        agent_name: Some("Release DRI".to_string()),
        status: "success".to_string(),
        started_at: ts(0),
        finished_at: Some(ts(30)),
        projection_updated_at: ts(30),
        external_system: "hsm".to_string(),
        quality_verdict: None,
        quality_score: None,
        quality_eval_run_id: None,
        quality_scorer_version: None,
        quality_evaluated_at: None,
        quality_expires_at: None,
    }
}

fn event(seq: i64, event_type: &str, at: DateTime<Utc>) -> RunExecutionEventRow {
    RunExecutionEventRow {
        id: Uuid::from_u128(1000 + seq as u128),
        run_id: run().id,
        event_seq: seq,
        event_type: event_type.to_string(),
        phase: None,
        ts: at,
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

fn str_attr<'a>(plan: &'a SpanPlan, key: &str) -> Option<&'a str> {
    match plan.attr(key) {
        Some(AttrValue::Str(s)) => Some(s.as_str()),
        _ => None,
    }
}

fn int_attr(plan: &SpanPlan, key: &str) -> Option<i64> {
    match plan.attr(key) {
        Some(AttrValue::Int(i)) => Some(*i),
        _ => None,
    }
}

#[test]
fn root_span_carries_agent_identity_and_run_window() {
    let plans = plan_run_spans(&run(), &[]);
    assert_eq!(
        plans.len(),
        1,
        "a run with no events is still one agent span"
    );
    let root = &plans[0];
    assert_eq!(root.role, SpanRole::Agent);
    assert_eq!(root.name, "invoke_agent Release DRI");
    assert_eq!(
        str_attr(root, "gen_ai.operation.name"),
        Some("invoke_agent")
    );
    assert_eq!(str_attr(root, "gen_ai.agent.name"), Some("Release DRI"));
    assert_eq!(
        str_attr(root, "gen_ai.conversation.id"),
        Some(&*Uuid::from_u128(9).to_string())
    );
    assert_eq!(
        str_attr(root, "hsm.company_id"),
        Some(&*Uuid::from_u128(7).to_string())
    );
    assert_eq!(root.start, ts(0));
    assert_eq!(root.end, ts(30));
    assert!(root.error.is_none());
    assert_eq!(root.trace_id, *run().id.as_bytes());
    assert!(root.parent_span_id.is_none());
}

#[test]
fn root_span_carries_attributable_quality_verdict() {
    let mut evaluated = run();
    evaluated.quality_verdict = Some("pass".to_string());
    evaluated.quality_score = Some(0.91);
    evaluated.quality_eval_run_id = Some(Uuid::from_u128(42));
    evaluated.quality_scorer_version = Some("scorer-v7".to_string());
    evaluated.quality_evaluated_at = Some(ts(28));
    evaluated.quality_expires_at = Some(ts(28) + ChronoDuration::hours(24));

    let plans = plan_run_spans(&evaluated, &[]);
    let root = &plans[0];
    assert_eq!(str_attr(root, "eval.verdict"), Some("pass"));
    assert_eq!(root.attr("eval.score"), Some(&AttrValue::Float(0.91)));
    assert_eq!(
        str_attr(root, "eval.run.id"),
        Some(&*Uuid::from_u128(42).to_string())
    );
    assert_eq!(str_attr(root, "eval.scorer.version"), Some("scorer-v7"));
    assert_eq!(
        str_attr(root, "eval.evaluated_at"),
        Some(&*ts(28).to_rfc3339())
    );
}

#[test]
fn model_call_becomes_chat_span_with_token_usage() {
    let mut call = event(3, "model_call_completed", ts(10));
    call.requested_model = Some("claude-sonnet-5".to_string());
    call.effective_model = Some("claude-sonnet-5".to_string());
    call.provider = Some("anthropic".to_string());
    call.prompt_tokens = Some(1200);
    call.completion_tokens = Some(340);
    call.total_tokens = Some(1540);
    call.cost_usd = Some(0.0123);
    call.duration_ms = Some(2500);
    let plans = plan_run_spans(&run(), &[call]);
    assert_eq!(plans.len(), 2);
    let chat = &plans[1];
    assert_eq!(chat.role, SpanRole::Llm);
    assert_eq!(chat.name, "chat claude-sonnet-5");
    assert_eq!(chat.parent_span_id, Some(plans[0].span_id));
    assert_eq!(str_attr(chat, "gen_ai.operation.name"), Some("chat"));
    assert_eq!(
        str_attr(chat, "gen_ai.request.model"),
        Some("claude-sonnet-5")
    );
    assert_eq!(str_attr(chat, "gen_ai.provider.name"), Some("anthropic"));
    assert_eq!(int_attr(chat, "gen_ai.usage.input_tokens"), Some(1200));
    assert_eq!(int_attr(chat, "gen_ai.usage.output_tokens"), Some(340));
    assert_eq!(chat.end, ts(10));
    assert_eq!(
        chat.start,
        ts(10) - ChronoDuration::milliseconds(2500),
        "start is end minus duration"
    );
    assert!(chat.error.is_none());
}

#[test]
fn tool_start_and_complete_pair_into_one_span_by_call_id() {
    let mut start = event(4, "tool_start", ts(12));
    start.tool_name = Some("validate-delivery".to_string());
    start.payload = SqlxJson(
        json!({"call_id": "call-1", "tool_name": "validate-delivery", "input": {"secret": "should never export"}}),
    );
    let mut done = event(6, "tool_complete", ts(15));
    done.tool_name = Some("validate-delivery".to_string());
    done.payload = SqlxJson(
        json!({"call_id": "call-1", "tool_name": "validate-delivery", "success": true, "output_len": 812}),
    );
    let plans = plan_run_spans(&run(), &[start, done]);
    assert_eq!(plans.len(), 2, "start+complete collapse to one tool span");
    let tool = &plans[1];
    assert_eq!(tool.role, SpanRole::Tool);
    assert_eq!(tool.name, "execute_tool validate-delivery");
    assert_eq!(tool.start, ts(12));
    assert_eq!(tool.end, ts(15));
    assert_eq!(
        str_attr(tool, "gen_ai.tool.name"),
        Some("validate-delivery")
    );
    assert_eq!(str_attr(tool, "gen_ai.tool.call.id"), Some("call-1"));
    assert_eq!(int_attr(tool, "hsm.tool.output_len"), Some(812));
    assert_eq!(tool.attr("hsm.tool.success"), Some(&AttrValue::Bool(true)));
    assert_eq!(
        tool.span_id,
        span_id_for(run().id, 4),
        "span id is anchored on the start event"
    );
    let dumped = format!("{:?}", tool.attributes);
    assert!(
        !dumped.contains("should never export"),
        "tool input must not leak into attributes"
    );
}

#[test]
fn tool_error_sets_error_status_with_bounded_message() {
    let mut start = event(2, "tool_start", ts(5));
    start.tool_name = Some("shell".to_string());
    start.payload = SqlxJson(json!({"call_id": "c9"}));
    let mut err = event(3, "tool_error", ts(6));
    err.tool_name = Some("shell".to_string());
    err.error_code = Some("shell_nonzero_exit".to_string());
    let long_message = "x".repeat(1000);
    err.payload = SqlxJson(json!({"call_id": "c9", "success": false, "message": long_message}));
    let plans = plan_run_spans(&run(), &[start, err]);
    let tool = &plans[1];
    let error = tool
        .error
        .as_deref()
        .expect("tool_error marks the span errored");
    assert!(
        error.chars().count() <= ERROR_MESSAGE_MAX_CHARS + 1,
        "message is truncated: {}",
        error.len()
    );
    assert_eq!(str_attr(tool, "hsm.error_code"), Some("shell_nonzero_exit"));
    assert_eq!(tool.attr("hsm.tool.success"), Some(&AttrValue::Bool(false)));
}

#[test]
fn orphaned_tool_start_ends_with_the_run_and_is_flagged() {
    let mut start = event(2, "tool_start", ts(5));
    start.tool_name = Some("web_fetch".to_string());
    let plans = plan_run_spans(&run(), &[start]);
    assert_eq!(plans.len(), 2);
    let tool = &plans[1];
    assert_eq!(tool.end, ts(30), "orphan closes at run end");
    assert_eq!(
        tool.error.as_deref(),
        Some("tool_start without tool_complete")
    );
}

#[test]
fn failed_run_marks_root_with_ledger_error_code() {
    let mut failed = run();
    failed.status = "error".to_string();
    let mut err = event(1, "execution_error", ts(20));
    err.error_code = Some("worker_timeout".to_string());
    let plans = plan_run_spans(&failed, &[err]);
    let root = &plans[0];
    assert_eq!(root.error.as_deref(), Some("worker_timeout"));
    assert_eq!(str_attr(root, "hsm.error_code"), Some("worker_timeout"));
    assert_eq!(str_attr(root, "hsm.run_status"), Some("error"));
}

#[test]
fn unfinished_run_ends_at_last_event_not_before_start() {
    let mut open = run();
    open.finished_at = None;
    let plans = plan_run_spans(&open, &[event(1, "state_change", ts(4))]);
    assert_eq!(plans[0].end, ts(4));
    let plans = plan_run_spans(&open, &[]);
    assert_eq!(plans[0].end, ts(0), "never earlier than started_at");
}

#[test]
fn ids_are_deterministic_and_distinct() {
    let a = span_id_for(run().id, 0);
    let b = span_id_for(run().id, 0);
    let c = span_id_for(run().id, 1);
    assert_eq!(a, b, "same run + seq re-projects to the same span id");
    assert_ne!(a, c);
    assert_ne!(a, [0u8; 8]);
    let other = Uuid::from_u128(99);
    assert_ne!(span_id_for(other, 0), a);
    assert_ne!(trace_id_for_run(other), trace_id_for_run(run().id));
}

#[test]
fn children_sorted_by_start_after_root() {
    let mut late = event(2, "model_call_completed", ts(20));
    late.model = Some("m".to_string());
    late.duration_ms = Some(1000);
    let mut early_start = event(3, "tool_start", ts(3));
    early_start.tool_name = Some("t".to_string());
    let mut early_done = event(4, "tool_complete", ts(4));
    early_done.tool_name = Some("t".to_string());
    let plans = plan_run_spans(&run(), &[late, early_start, early_done]);
    assert_eq!(plans[0].role, SpanRole::Agent);
    assert_eq!(
        plans[1].role,
        SpanRole::Tool,
        "tool at t=3 precedes chat at t=19"
    );
    assert_eq!(plans[2].role, SpanRole::Llm);
}

#[test]
fn fallback_agent_name_when_run_has_no_agent() {
    let mut anon = run();
    anon.agent_name = None;
    anon.company_agent_id = None;
    let plans = plan_run_spans(&anon, &[]);
    assert_eq!(plans[0].name, format!("invoke_agent {FALLBACK_AGENT_NAME}"));
    assert!(plans[0].attr("gen_ai.agent.id").is_none());
}

#[test]
fn desktop_receipt_failure_exposes_only_classified_reason_in_attributes() {
    let mut failure = event(1, "runtime_turn_failed", ts(8));
    failure.error_code = Some("desktop_turn_failed".into());
    failure.payload = SqlxJson(json!({
        "error": "Company OS tool private_tool has no successful result"
    }));
    let mut failed_run = run();
    failed_run.status = "error".into();
    let spans = plan_run_spans(&failed_run, &[failure]);
    assert_eq!(
        str_attr(&spans[0], "hsm.error_code"),
        Some("tool_result_unverified")
    );
    assert_eq!(
        str_attr(&spans[1], "hsm.failure_class"),
        Some("tool_runtime")
    );
    assert_eq!(
        str_attr(&spans[1], "hsm.reason_code"),
        Some("tool_result_unverified")
    );
    assert!(!format!("{:?}", spans[1].attributes).contains("private_tool"));
}

#[test]
fn recovered_turn_does_not_explain_a_later_terminal_failure() {
    let mut failure = event(1, "runtime_turn_failed", ts(8));
    failure.payload = SqlxJson(json!({"error":"No API key found for provider"}));
    let recovered = event(2, "runtime_turn_completed", ts(9));
    let mut failed_run = run();
    failed_run.status = "error".into();
    let spans = plan_run_spans(&failed_run, &[failure, recovered]);
    assert_eq!(str_attr(&spans[0], "hsm.error_code"), None);
    assert_eq!(
        str_attr(&spans[1], "hsm.reason_code"),
        Some("provider_key_missing")
    );
}

#[test]
fn turn_receipts_become_chat_spans_spanning_from_previous_event() {
    let mut plan = event(1, "turn_plan", ts(1));
    plan.lane = Some("worker_full".to_string());
    plan.backend = Some("native_hermes".to_string());
    plan.model = Some("qwen2.5:1.5b".to_string());
    plan.payload = SqlxJson(
        json!({"plan": {"provider": "ollama", "reason": "request_force_worker_dispatch", "work_mode": "task_plan"}}),
    );
    let mut turn1 = event(2, "runtime_turn_completed", ts(8));
    turn1.model = Some("openrouter/cohere/north-mini-code:free".to_string());
    turn1.requested_model = turn1.model.clone();
    turn1.effective_model = turn1.model.clone();
    turn1.provider = Some("omp".to_string());
    turn1.backend = Some("company_os_provider_broker".to_string());
    turn1.lane = Some("zeron_desktop".to_string());
    turn1.payload = SqlxJson(
        json!({"outcome": "completed", "turn_sequence": 1, "receipt": {"raw": "never exported"}}),
    );
    let mut turn2 = event(3, "runtime_turn_failed", ts(14));
    turn2.model = Some("claude-fable-5".to_string());
    turn2.provider = Some("claude-code".to_string());
    turn2.error_code = Some("desktop_turn_failed".to_string());
    turn2.payload = SqlxJson(
        json!({"outcome": "failed", "turn_sequence": 2, "error": "provider error: session/prompt: Authentication required"}),
    );
    let plans = plan_run_spans(&run(), &[plan, turn1, turn2]);
    assert_eq!(
        plans.len(),
        3,
        "turn_plan annotates the root; two turns become two chat spans"
    );
    let root = &plans[0];
    assert_eq!(str_attr(root, "hsm.route.lane"), Some("worker_full"));
    assert_eq!(str_attr(root, "hsm.route.provider"), Some("ollama"));
    assert_eq!(
        str_attr(root, "hsm.route.reason"),
        Some("request_force_worker_dispatch")
    );
    let first = &plans[1];
    assert_eq!(first.role, SpanRole::Llm);
    assert_eq!(first.name, "chat openrouter/cohere/north-mini-code:free");
    assert_eq!(
        first.start,
        ts(1),
        "first turn starts at the previous ledger event"
    );
    assert_eq!(first.end, ts(8));
    assert_eq!(str_attr(first, "gen_ai.provider.name"), Some("omp"));
    assert_eq!(int_attr(first, "hsm.turn_sequence"), Some(1));
    assert!(first.error.is_none());
    assert!(!format!("{:?}", first.attributes).contains("never exported"));
    let second = &plans[2];
    assert_eq!(
        second.start,
        ts(8),
        "second turn starts where the first ended"
    );
    assert_eq!(second.end, ts(14));
    assert!(second
        .error
        .as_deref()
        .unwrap_or("")
        .contains("Authentication required"));
    assert_eq!(
        str_attr(second, "hsm.error_code"),
        Some("desktop_turn_failed")
    );
}

#[test]
fn terminal_receipt_puts_run_level_model_and_usage_on_root() {
    let mut done = event(5, "execution_complete", ts(29));
    done.model = Some("openrouter/stealth/ox-alpha".to_string());
    done.effective_model = done.model.clone();
    done.provider = Some("omp".to_string());
    done.backend = Some("hsm_native_worker".to_string());
    done.model_source = Some("zeron_selected".to_string());
    done.payload = SqlxJson(
        json!({"usage": {"prompt_tokens": 900, "completion_tokens": 120, "total_tokens": 1020}, "cost_usd": 0.004, "status": "success"}),
    );
    let plans = plan_run_spans(&run(), &[done]);
    assert_eq!(plans.len(), 1, "a terminal receipt is not a child span");
    let root = &plans[0];
    assert_eq!(
        str_attr(root, "gen_ai.request.model"),
        Some("openrouter/stealth/ox-alpha")
    );
    assert_eq!(str_attr(root, "gen_ai.provider.name"), Some("omp"));
    assert_eq!(
        int_attr(root, "gen_ai.usage.input_tokens"),
        Some(900),
        "usage falls back to the payload's usage object"
    );
    assert_eq!(int_attr(root, "gen_ai.usage.output_tokens"), Some(120));
    assert_eq!(
        root.attr("hsm.usage.cost_usd"),
        Some(&AttrValue::Float(0.004))
    );
    assert_eq!(str_attr(root, "hsm.model_source"), Some("zeron_selected"));
    assert!(root.error.is_none());
    assert_eq!(int_attr(root, "hsm.event_count"), Some(1));
}

#[test]
fn desktop_turn_summary_yields_tool_spans_and_usage() {
    // Real shape from the shared DB: the desktop harness serializes its turn
    // evidence as a JSON string under payload.summary.
    let summary = serde_json::json!({
        "schema": "hsm.company_os.turn_receipt.v1",
        "mcp_tools": ["company-os:company_os_search_memory", "company-os-desktop:desktop_click"],
        "mcp_tool_count": 2,
        "usage": {"input_tokens": 1500, "output_tokens": 220},
        "cost": null
    })
    .to_string();
    let mut turn = event(2, "runtime_turn_completed", ts(9));
    turn.model = Some("claude-fable-5".to_string());
    turn.provider = Some("claude-code".to_string());
    turn.payload =
        SqlxJson(json!({"outcome": "completed", "turn_sequence": 0, "summary": summary}));
    let plans = plan_run_spans(&run(), &[turn]);
    assert_eq!(plans.len(), 4, "root + chat + two execute_tool spans");
    let chat = plans
        .iter()
        .find(|p| p.role == SpanRole::Llm)
        .expect("chat span");
    assert_eq!(
        int_attr(chat, "gen_ai.usage.input_tokens"),
        Some(1500),
        "usage read from the summary string"
    );
    assert_eq!(int_attr(chat, "gen_ai.usage.output_tokens"), Some(220));
    assert_eq!(int_attr(chat, "hsm.turn_mcp_tool_count"), Some(2));
    let tools: Vec<&SpanPlan> = plans.iter().filter(|p| p.role == SpanRole::Tool).collect();
    assert_eq!(tools.len(), 2);
    // Both tool spans share the turn-end timestamp, so their order among
    // themselves follows the deterministic span id, not the tool list.
    let mut names: Vec<&str> = tools
        .iter()
        .filter_map(|t| str_attr(t, "gen_ai.tool.name"))
        .collect();
    names.sort_unstable();
    assert_eq!(
        names,
        vec![
            "company-os-desktop:desktop_click",
            "company-os:company_os_search_memory"
        ]
    );
    assert_eq!(
        tools[0].start,
        ts(9),
        "tool timing is unknown, so it is pinned to the turn end"
    );
    assert_eq!(tools[0].end, ts(9));
    assert_ne!(
        tools[0].span_id, tools[1].span_id,
        "each tool gets its own deterministic id"
    );
    assert_eq!(int_attr(&plans[0], "hsm.child_span_count"), Some(3));
}

#[test]
fn turn_summary_parser_ignores_zero_usage_and_garbage() {
    let zero = parse_turn_summary(
        &json!({"summary": "{\"usage\":{\"input_tokens\":0,\"output_tokens\":0},\"mcp_tools\":[]}"}),
    );
    assert_eq!(
        zero.input_tokens, None,
        "zero is 'not reported', not a measurement"
    );
    assert!(zero.mcp_tools.is_empty());
    let garbage = parse_turn_summary(&json!({"summary": "mcp_tool_count=0"}));
    assert_eq!(garbage, Default::default());
    let absent = parse_turn_summary(&json!({}));
    assert_eq!(absent, Default::default());
}

#[test]
fn typed_receipt_evidence_wins_over_legacy_summary() {
    let payload = json!({
        "summary": "{\"mcp_tools\":[\"legacy:tool\"],\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}",
        "receipt": {"prompt_tokens": 800, "completion_tokens": 90, "tool_calls": ["company-os:company_os_why"]}
    });
    let evidence = parse_turn_summary(&payload);
    assert_eq!(
        evidence.mcp_tools,
        vec!["company-os:company_os_why".to_string()]
    );
    assert_eq!(evidence.input_tokens, Some(800));
    assert_eq!(evidence.output_tokens, Some(90));
}
