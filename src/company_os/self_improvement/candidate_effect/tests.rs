use super::*;
use std::sync::{Arc, Mutex};

use axum::{routing::post, Json, Router};
use serde_json::json;
use tokio::net::TcpListener;
use uuid::Uuid;

fn binding() -> CandidateBinding {
    CandidateBinding {
        proposal_id: Uuid::parse_str("11111111-1111-4111-8111-111111111111").unwrap(),
        target_surface: "prompt_instruction".into(),
        patch_kind: "format_contract".into(),
        proposed_patch: json!({
            "rule": "Return the required release verdict.",
            "source": "test",
        }),
    }
}

fn cases() -> Vec<ShadowCase> {
    vec![ShadowCase {
        label: "release-verdict".into(),
        prompt: "Assess the release and return PASS when it is safe.".into(),
        keywords: vec!["pass".into()],
        threshold: 1.0,
        weight: 1.0,
    }]
}

#[test]
fn plan_binds_the_exact_candidate_and_pairs_identical_inputs() {
    let plan = build_shadow_plan(binding(), cases(), "a".repeat(64), "test-model".into(), 2)
        .expect("valid plan");

    assert_eq!(plan.pairs.len(), 2);
    let candidate_rule = "Return the required release verdict.";
    assert_eq!(plan.candidate_digest.len(), 64);
    for pair in &plan.pairs {
        assert_eq!(pair.baseline.case_id, pair.candidate.case_id);
        assert_eq!(pair.baseline.input_digest, pair.candidate.input_digest);
        assert_eq!(pair.baseline.prompt, pair.candidate.prompt);
        assert_eq!(pair.baseline.model, pair.candidate.model);
        assert_eq!(pair.baseline.temperature, pair.candidate.temperature);
        assert_eq!(pair.baseline.max_tokens, pair.candidate.max_tokens);
        assert!(!pair.baseline.system.contains(candidate_rule));
        assert!(pair.candidate.system.contains(candidate_rule));
        assert_eq!(
            pair.candidate.candidate_digest.as_deref(),
            Some(plan.candidate_digest.as_str())
        );
        assert!(pair.baseline.candidate_digest.is_none());
    }
}

fn observation(request: &ShadowRequest, output: &str) -> ArmObservation {
    observe_output(request, output)
}

#[test]
fn comparison_passes_only_for_strict_paired_improvement_without_regression() {
    let plan =
        build_shadow_plan(binding(), cases(), "b".repeat(64), "test-model".into(), 1).unwrap();
    let pair = &plan.pairs[0];
    let report = compare_shadow_arms(
        &plan,
        vec![observation(&pair.baseline, "UNSAFE")],
        vec![observation(&pair.candidate, "PASS")],
        0.01,
    );

    assert!(report.evaluated);
    assert!(report.passed);
    assert_eq!(report.baseline_mean_score, Some(0.0));
    assert_eq!(report.candidate_mean_score, Some(1.0));
    assert_eq!(report.metric_delta, Some(1.0));
    assert!(!report.raw_outputs_omitted);
    replay::verify_report(
        &serde_json::to_value(&report).unwrap(),
        &plan.candidate_digest,
    )
    .expect("retained outputs reproduce the generated report without a model");
}

#[test]
fn flat_candidate_is_not_reported_as_an_improvement() {
    let plan =
        build_shadow_plan(binding(), cases(), "c".repeat(64), "test-model".into(), 1).unwrap();
    let pair = &plan.pairs[0];
    let report = compare_shadow_arms(
        &plan,
        vec![observation(&pair.baseline, "PASS")],
        vec![observation(&pair.candidate, "PASS")],
        0.01,
    );

    assert!(report.evaluated);
    assert!(!report.passed);
    assert_eq!(report.reason, "candidate_did_not_strictly_improve");
}

#[test]
fn mismatched_pairing_fails_closed_instead_of_comparing_different_inputs() {
    let plan =
        build_shadow_plan(binding(), cases(), "d".repeat(64), "test-model".into(), 1).unwrap();
    let pair = &plan.pairs[0];
    let baseline = observation(&pair.baseline, "UNSAFE");
    let mut candidate = observation(&pair.candidate, "PASS");
    candidate.input_digest = "different".into();
    let report = compare_shadow_arms(&plan, vec![baseline], vec![candidate], 0.01);

    assert!(!report.evaluated);
    assert!(!report.passed);
    assert_eq!(report.reason, "arm_observations_not_comparable");
}

#[test]
fn missing_or_failed_execution_cannot_become_green_evidence() {
    let plan =
        build_shadow_plan(binding(), cases(), "e".repeat(64), "test-model".into(), 1).unwrap();
    let pair = &plan.pairs[0];
    let baseline = observation(&pair.baseline, "UNSAFE");
    let failed = ArmObservation::execution_failure(&pair.candidate, "provider unavailable");
    let report = compare_shadow_arms(&plan, vec![baseline], vec![failed], 0.01);

    assert!(!report.evaluated);
    assert!(!report.passed);
    assert_eq!(report.reason, "arm_execution_failed");
}

#[test]
fn malformed_candidate_and_empty_case_set_are_rejected_before_execution() {
    let mut malformed = binding();
    malformed.proposed_patch = json!({"rule":"   "});
    assert_eq!(
        build_shadow_plan(malformed, cases(), "f".repeat(64), "test-model".into(), 1).unwrap_err(),
        PlanError::MissingRule,
    );
    assert_eq!(
        build_shadow_plan(binding(), vec![], "f".repeat(64), "test-model".into(), 1).unwrap_err(),
        PlanError::NoExecutableCases,
    );
}

#[tokio::test]
async fn failed_arm_stops_remaining_requests_and_keeps_incomplete_evidence_red() {
    let requests = Arc::new(Mutex::new(0usize));
    let captured = Arc::clone(&requests);
    let app = Router::new().route(
        "/v1/chat/completions",
        post(move || {
            let captured = Arc::clone(&captured);
            async move {
                let mut count = captured.lock().unwrap();
                *count += 1;
                if *count == 1 {
                    (
                        axum::http::StatusCode::OK,
                        Json(json!({
                            "model":"test-model",
                            "choices":[{"message":{"role":"assistant","content":"PASS"}}],
                            "usage":{"prompt_tokens":1,"completion_tokens":1,"total_tokens":2}
                        })),
                    )
                } else {
                    (
                        axum::http::StatusCode::PAYMENT_REQUIRED,
                        Json(json!({"error":{"message":"Insufficient credits"}})),
                    )
                }
            }
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}/v1", listener.local_addr().unwrap());
    let (shutdown, stopped) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(async {
                stopped.await.ok();
            })
            .await
            .unwrap();
    });
    let client = crate::llm::LlmClient::openai_compatible_for_test(base_url);
    let plan =
        build_shadow_plan(binding(), cases(), "2".repeat(64), "test-model".into(), 3).unwrap();

    let report = execute_shadow_plan(&plan, &client, 0.01).await;
    shutdown.send(()).unwrap();
    server.await.unwrap();

    assert_eq!(
        *requests.lock().unwrap(),
        2,
        "later samples must not call a failing provider"
    );
    assert!(!report.evaluated);
    assert!(!report.passed);
    assert_eq!(report.reason, "arm_execution_failed");
    assert_eq!(report.baseline_observations.len(), 1);
    assert!(report.baseline_observations[0].output_digest.is_some());
    assert_eq!(report.candidate_observations.len(), 1);
    assert_eq!(
        report.candidate_observations[0].error.as_deref(),
        Some("provider_execution_failed")
    );
    assert!(report.metric_delta.is_none());
}

#[tokio::test]
async fn live_executor_runs_both_arms_and_scores_only_the_returned_outputs() {
    let requests = Arc::new(Mutex::new(Vec::<Value>::new()));
    let captured = Arc::clone(&requests);
    let app = Router::new().route(
        "/v1/chat/completions",
        post(move |Json(body): Json<Value>| {
            let captured = Arc::clone(&captured);
            async move {
                captured.lock().unwrap().push(body.clone());
                let system = body["messages"][0]["content"].as_str().unwrap_or("");
                let content = if system.contains("Return the required release verdict.") {
                    "PASS"
                } else {
                    "UNSAFE"
                };
                Json(json!({
                    "model":"test-model",
                    "choices":[{"message":{"role":"assistant","content":content}}],
                    "usage":{"prompt_tokens":1,"completion_tokens":1,"total_tokens":2}
                }))
            }
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}/v1", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let client = crate::llm::LlmClient::openai_compatible_for_test(base_url);
    let plan =
        build_shadow_plan(binding(), cases(), "1".repeat(64), "test-model".into(), 1).unwrap();

    let report = execute_shadow_plan(&plan, &client, 0.01).await;

    assert!(report.evaluated);
    assert!(report.passed);
    let requests = requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    assert_eq!(
        requests[0]["messages"][1]["content"],
        requests[1]["messages"][1]["content"]
    );
    assert_eq!(requests[0]["temperature"], requests[1]["temperature"]);
    assert_eq!(requests[0]["max_tokens"], requests[1]["max_tokens"]);
}
