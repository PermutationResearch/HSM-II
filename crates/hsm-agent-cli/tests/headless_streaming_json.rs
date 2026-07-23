use std::sync::{Arc, Mutex};

use axum::{extract::State, http::StatusCode, routing::post, Json, Router};
use serde_json::{json, Value};
use tokio::{net::TcpListener, process::Command};

async fn serve(router: Router) -> (String, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}/v1", listener.local_addr().unwrap());
    let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (base_url, task)
}

fn parse_lines(stdout: &[u8]) -> Vec<Value> {
    std::str::from_utf8(stdout)
        .expect("stdout UTF-8")
        .lines()
        .map(|line| serde_json::from_str(line).expect("every stdout line is JSON"))
        .collect()
}

fn terminal_count(events: &[Value]) -> usize {
    events
        .iter()
        .filter(|event| matches!(event["type"].as_str(), Some("run.completed" | "run.failed")))
        .count()
}

fn journal_path(name: &str) -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    std::env::temp_dir()
        .join(format!(
            "hsm-agent-{name}-{}-{nanos}.jsonl",
            std::process::id()
        ))
        .display()
        .to_string()
}

#[tokio::test]
async fn process_streams_versioned_events_and_success_terminal() {
    let requests = Arc::new(Mutex::new(Vec::<Value>::new()));
    let router = Router::new()
        .route(
            "/v1/chat/completions",
            post(
                |State(requests): State<Arc<Mutex<Vec<Value>>>>, Json(body): Json<Value>| async move {
                    requests.lock().unwrap().push(body);
                    Json(json!({
                        "choices": [{"message": {"role": "assistant", "content": "hello back"}}],
                        "usage": {"total_tokens": 7}
                    }))
                },
            ),
        )
        .with_state(Arc::clone(&requests));
    let (base_url, server) = serve(router).await;
    let journal = journal_path("success");
    let output = Command::new(env!("CARGO_BIN_EXE_hsm_agent"))
        .args([
            "--prompt",
            "hello",
            "--provider-base-url",
            &base_url,
            "--model",
            "fake-model",
            "--session-id",
            "headless-success",
            "--journal-path",
            &journal,
            "--output-format",
            "streaming-json",
        ])
        .output()
        .await
        .unwrap();
    server.abort();

    assert!(
        output.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty());
    let events = parse_lines(&output.stdout);
    assert!(events.iter().all(|event| event["protocol_version"] == 1));
    assert!(events
        .iter()
        .all(|event| event["session_id"] == "headless-success"));
    assert_eq!(events.first().unwrap()["type"], "run.started");
    assert_eq!(events.last().unwrap()["type"], "run.completed");
    assert_eq!(
        events.last().unwrap()["payload"]["final_message"],
        "hello back"
    );
    assert_eq!(terminal_count(&events), 1);
    assert_eq!(
        events
            .iter()
            .map(|event| event["seq"].as_u64().unwrap())
            .collect::<Vec<_>>(),
        (1..=events.len() as u64).collect::<Vec<_>>()
    );
    let requests = requests.lock().unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0]["messages"][0]["content"], "hello");
}

#[tokio::test]
async fn repeated_session_restores_turn_from_the_durable_provider_journal() {
    let keys = Arc::new(Mutex::new(Vec::<String>::new()));
    let router =
        Router::new()
            .route(
                "/v1/chat/completions",
                post(
                    |State(keys): State<Arc<Mutex<Vec<String>>>>,
                     headers: axum::http::HeaderMap| async move {
                        keys.lock().unwrap().push(
                            headers
                                .get("idempotency-key")
                                .unwrap()
                                .to_str()
                                .unwrap()
                                .to_owned(),
                        );
                        Json(json!({
                            "choices": [{"message": {"role": "assistant", "content": "ok"}}]
                        }))
                    },
                ),
            )
            .with_state(Arc::clone(&keys));
    let (base_url, server) = serve(router).await;
    let journal = journal_path("restart");

    for prompt in ["one", "two"] {
        let output = Command::new(env!("CARGO_BIN_EXE_hsm_agent"))
            .args([
                "--prompt",
                prompt,
                "--provider-base-url",
                &base_url,
                "--model",
                "fake-model",
                "--session-id",
                "headless-restart",
                "--journal-path",
                &journal,
            ])
            .output()
            .await
            .unwrap();
        assert!(
            output.status.success(),
            "stderr={}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    server.abort();

    assert_eq!(
        *keys.lock().unwrap(),
        vec![
            "headless-restart:1".to_owned(),
            "headless-restart:2".to_owned()
        ]
    );
    let records = std::fs::read_to_string(journal).unwrap();
    assert_eq!(
        records.lines().count(),
        6,
        "intent/accepted/finish per call"
    );
}

#[tokio::test]
async fn simultaneous_processes_allocate_unique_turns_and_preserve_json_lines() {
    const RUNS: usize = 4;
    let keys = Arc::new(Mutex::new(Vec::<String>::new()));
    let router =
        Router::new()
            .route(
                "/v1/chat/completions",
                post(
                    |State(keys): State<Arc<Mutex<Vec<String>>>>,
                     headers: axum::http::HeaderMap| async move {
                        keys.lock().unwrap().push(
                            headers
                                .get("idempotency-key")
                                .unwrap()
                                .to_str()
                                .unwrap()
                                .to_owned(),
                        );
                        Json(json!({
                            "choices": [{"message": {"role": "assistant", "content": "ok"}}]
                        }))
                    },
                ),
            )
            .with_state(Arc::clone(&keys));
    let (base_url, server) = serve(router).await;
    let journal = journal_path("concurrent-restart");
    let mut processes = tokio::task::JoinSet::new();

    for index in 0..RUNS {
        let base_url = base_url.clone();
        let journal = journal.clone();
        processes.spawn(async move {
            Command::new(env!("CARGO_BIN_EXE_hsm_agent"))
                .args([
                    "--prompt",
                    &format!("concurrent-{index}"),
                    "--provider-base-url",
                    &base_url,
                    "--model",
                    "fake-model",
                    "--session-id",
                    "headless-concurrent",
                    "--journal-path",
                    &journal,
                ])
                .output()
                .await
                .unwrap()
        });
    }

    while let Some(output) = processes.join_next().await {
        let output = output.unwrap();
        assert!(
            output.status.success(),
            "stderr={}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    server.abort();

    let mut observed_keys = keys.lock().unwrap().clone();
    observed_keys.sort();
    assert_eq!(
        observed_keys,
        (1..=RUNS)
            .map(|turn| format!("headless-concurrent:{turn}"))
            .collect::<Vec<_>>()
    );
    let records = std::fs::read_to_string(journal).unwrap();
    let parsed = records
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).expect("journal line must be valid JSON"))
        .collect::<Vec<_>>();
    assert_eq!(parsed.len(), RUNS * 3, "intent/accepted/finish per call");
}

#[tokio::test]
async fn process_emits_failure_terminal_and_nonzero_exit() {
    let router = Router::new().route(
        "/v1/chat/completions",
        post(|| async { (StatusCode::BAD_REQUEST, "bad request") }),
    );
    let (base_url, server) = serve(router).await;
    let journal = journal_path("failure");
    let output = Command::new(env!("CARGO_BIN_EXE_hsm_agent"))
        .args([
            "--prompt",
            "fail",
            "--provider-base-url",
            &base_url,
            "--model",
            "fake-model",
            "--session-id",
            "headless-failure",
            "--journal-path",
            &journal,
            "--output-format",
            "streaming-json",
        ])
        .output()
        .await
        .unwrap();
    server.abort();

    assert!(!output.status.success());
    let events = parse_lines(&output.stdout);
    assert_eq!(events.first().unwrap()["type"], "run.started");
    assert_eq!(events.last().unwrap()["type"], "run.failed");
    assert_eq!(terminal_count(&events), 1);
}

#[tokio::test]
async fn preflight_configuration_failure_is_typed_not_silent() {
    const MISSING_KEY: &str = "HSM_HEADLESS_TEST_MISSING_KEY";
    let journal = journal_path("config-failure");
    let output = Command::new(env!("CARGO_BIN_EXE_hsm_agent"))
        .args([
            "--prompt",
            "hello",
            "--provider-base-url",
            "http://127.0.0.1:1/v1",
            "--model",
            "fake-model",
            "--session-id",
            "headless-config-failure",
            "--journal-path",
            &journal,
            "--api-key-env",
            MISSING_KEY,
            "--output-format",
            "streaming-json",
        ])
        .env_remove(MISSING_KEY)
        .output()
        .await
        .unwrap();

    assert!(!output.status.success());
    let events = parse_lines(&output.stdout);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["protocol_version"], 1);
    assert_eq!(events[0]["session_id"], "headless-config-failure");
    assert_eq!(events[0]["seq"], 1);
    assert_eq!(events[0]["type"], "run.failed");
    assert!(String::from_utf8_lossy(&output.stderr).contains("is unset"));
}

#[tokio::test]
async fn malformed_cli_invocation_emits_one_typed_failure() {
    let output = Command::new(env!("CARGO_BIN_EXE_hsm_agent"))
        .args([
            "--prompt",
            "hello",
            "--provider-base-url",
            "http://127.0.0.1:1/v1",
            "--output-format",
            "streaming-json",
        ])
        .output()
        .await
        .unwrap();

    assert_eq!(output.status.code(), Some(2));
    let events = parse_lines(&output.stdout);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["protocol_version"], 1);
    assert_eq!(events[0]["seq"], 1);
    assert_eq!(events[0]["type"], "run.failed");
    assert_eq!(terminal_count(&events), 1);
    assert!(String::from_utf8_lossy(&output.stderr).contains("--model"));
}
