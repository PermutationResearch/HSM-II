use std::io::Cursor;
use std::time::Duration;

use hsm_agent_cli::run_replay_streaming_json;

#[tokio::test]
async fn replay_jsonl_runs_the_real_runtime_without_provider_configuration() {
    let recording = serde_json::json!({
        "protocol_version": 1,
        "session_id": "cli-replay",
        "seq": 1,
        "type": "model.call.completed",
        "payload": {
            "response": {
                "message": "replayed from cli",
                "tool_calls": [],
                "total_tokens": null
            }
        }
    })
    .to_string();
    let mut output = Cursor::new(Vec::new());
    let success = run_replay_streaming_json(&recording, "ignored".into(), &mut output)
        .await
        .expect("replay should run");
    assert!(success);
    let text = String::from_utf8(output.into_inner()).unwrap();
    assert!(text.contains("model.call.started"));
    assert!(text.contains("replayed from cli"));
    assert!(text.contains("run.completed"));
}

#[tokio::test]
async fn replay_jsonl_accepts_fault_override_sidecar_and_reports_failure() {
    let recording = serde_json::json!({
        "protocol_version": 1,
        "session_id": "cli-replay-fault",
        "seq": 1,
        "type": "model.call.completed",
        "payload": {
            "response": {
                "message": "never returned",
                "tool_calls": [],
                "total_tokens": null
            }
        }
    })
    .to_string();
    let overrides = serde_json::json!({
        "schema": "hsm.agent.replay.overrides.v1",
        "overrides": [{
            "frame": 0,
            "fault": {"kind": "provider_failure", "message": "fixture outage", "permanent": true}
        }]
    })
    .to_string();
    let mut output = Cursor::new(Vec::new());
    let success = hsm_agent_cli::run_replay_streaming_json_with_overrides(
        &recording,
        Some(&overrides),
        "ignored".into(),
        &mut output,
    )
    .await
    .expect("replay should emit a terminal failure rather than reject the sidecar");
    assert!(!success);
    let text = String::from_utf8(output.into_inner()).unwrap();
    assert!(text.contains("run.failed"));
    assert!(text.contains("fixture outage"));
}

#[tokio::test]
async fn replay_jsonl_bounds_hang_and_cancelled_faults() {
    let recording = serde_json::json!({
        "protocol_version": 1,
        "session_id": "cli-replay-cancel",
        "seq": 1,
        "type": "model.call.completed",
        "payload": {"response": {"message": "never returned", "tool_calls": [], "total_tokens": null}}
    })
    .to_string();
    for kind in ["hang", "cancelled"] {
        let overrides = serde_json::json!({
            "schema": "hsm.agent.replay.overrides.v1",
            "overrides": [{"frame": 0, "fault": {"kind": kind}}]
        })
        .to_string();
        let mut output = Cursor::new(Vec::new());
        let result = tokio::time::timeout(
            Duration::from_secs(2),
            hsm_agent_cli::run_replay_streaming_json_with_overrides_and_timeout(
                &recording,
                Some(&overrides),
                "ignored".into(),
                &mut output,
                Some(Duration::from_millis(20)),
            ),
        )
        .await
        .expect("fault replay must be bounded")
        .expect("fault replay should emit a terminal event");
        assert!(!result);
        assert!(String::from_utf8(output.into_inner())
            .unwrap()
            .contains("run.failed"));
    }
}
