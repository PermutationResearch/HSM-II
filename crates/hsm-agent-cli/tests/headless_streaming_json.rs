use std::{
    process::Stdio,
    sync::{Arc, Mutex},
};

use axum::{extract::State, http::StatusCode, routing::post, Json, Router};
use serde_json::{json, Value};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    process::Command,
    time::{timeout, Duration},
};

async fn serve(router: Router) -> (String, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}/v1", listener.local_addr().unwrap());
    let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (base_url, task)
}

async fn stop_server(server: tokio::task::JoinHandle<()>) {
    server.abort();
    if let Err(error) = server.await {
        assert!(
            error.is_cancelled(),
            "fixture server failed before shutdown: {error}"
        );
    }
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

fn host_model_binding(model: &str) -> String {
    json!({
        "schema": "hsm.company_os.host_model_binding.v1",
        "provider": "openrouter",
        "model": model,
        "source": "company_adopted_fallback",
        "attestation": {
            "authority": "company_os",
            "reference": format!("company_active_model:{model}"),
        },
        "fallback_policy": "company_adopted",
        "fallback_reason": "headless test fallback",
        "requested_model": null,
        "effective_model": model,
    })
    .to_string()
}

fn agent_command_for(model: &str) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_hsm_agent"));
    command.args(["--max-attempts", "1"]);
    command.env(
        "HSM_AGENT_VERIFIED_HOST_MODEL_BINDING",
        host_model_binding(model),
    );
    command
}

fn agent_command() -> Command {
    agent_command_for("fake-model")
}

#[tokio::test]
async fn startup_trace_proves_the_real_pid_is_waiting_before_stdin() {
    let mut child = agent_command()
        .env("HSM_AGENT_STARTUP_TRACE", "1")
        .env("HSM_AGENT_STARTUP_ONLY", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let child_pid = child.id().expect("spawned child has a PID");
    let stderr = child.stderr.take().unwrap();
    let mut lines = BufReader::new(stderr).lines();

    let ready = timeout(Duration::from_secs(2), lines.next_line())
        .await
        .expect("readiness marker timeout")
        .unwrap()
        .expect("readiness marker missing");
    assert!(ready.contains("pre-input-ready-at="), "marker={ready}");
    assert!(
        ready.contains(&format!("pid={child_pid}")),
        "marker={ready}"
    );
    assert!(!ready.contains("input-accepted-at="));

    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"accept this input\n")
        .await
        .unwrap();
    let accepted = timeout(Duration::from_secs(2), lines.next_line())
        .await
        .expect("acceptance marker timeout")
        .unwrap()
        .expect("acceptance marker missing");
    assert!(accepted.contains("input-accepted-at="), "marker={accepted}");
    assert!(child.wait().await.unwrap().success());
}

#[tokio::test]
async fn post_input_probe_stops_before_provider_initialization() {
    let mut child = agent_command()
        .env("HSM_AGENT_STARTUP_TRACE", "1")
        .env("HSM_AGENT_PRE_PROVIDER_PROBE", "1")
        .args([
            "--provider-base-url",
            "http://127.0.0.1:1/v1",
            "--model",
            "probe-model",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let child_pid = child.id().expect("spawned child has a PID");
    let mut stdin = child.stdin.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let mut lines = BufReader::new(stderr).lines();

    let ready = timeout(Duration::from_secs(2), lines.next_line())
        .await
        .expect("readiness marker timeout")
        .unwrap()
        .expect("readiness marker missing");
    assert!(ready.contains("pre-input-ready-at="), "marker={ready}");
    stdin.write_all(b"accept this input\n").await.unwrap();
    let accepted = timeout(Duration::from_secs(2), lines.next_line())
        .await
        .expect("acceptance marker timeout")
        .unwrap()
        .expect("acceptance marker missing");
    assert!(accepted.contains("input-accepted-at="), "marker={accepted}");
    let pre_provider = timeout(Duration::from_secs(2), lines.next_line())
        .await
        .expect("pre-provider marker timeout")
        .unwrap()
        .expect("pre-provider marker missing");
    assert!(
        pre_provider.contains("pre-provider-ready-at="),
        "marker={pre_provider}"
    );
    assert!(
        pre_provider.contains(&format!("pid={child_pid}")),
        "marker={pre_provider}"
    );
    assert!(child.try_wait().unwrap().is_none());

    stdin.write_all(b"release\n").await.unwrap();
    drop(stdin);
    assert!(child.wait().await.unwrap().success());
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
    let output = agent_command()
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
    stop_server(server).await;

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
async fn provider_sse_delta_precedes_terminal_ndjson() {
    let router = Router::new().route(
        "/v1/chat/completions",
        post(|| async {
            (
                [("content-type", "text/event-stream")],
                concat!(
                    "data: {\"choices\":[{\"delta\":{\"content\":\"hello \"}}]}\n\n",
                    "data: {\"choices\":[{\"delta\":{\"content\":\"stream\"}}],\"usage\":{\"total_tokens\":4}}\n\n",
                    "data: [DONE]\n\n"
                ),
            )
        }),
    );
    let (base_url, server) = serve(router).await;
    let output = agent_command()
        .args([
            "--prompt",
            "hello",
            "--provider-base-url",
            &base_url,
            "--model",
            "fake-model",
            "--session-id",
            "headless-sse",
            "--output-format",
            "streaming-json",
        ])
        .output()
        .await
        .unwrap();
    stop_server(server).await;

    assert!(
        output.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    let events = parse_lines(&output.stdout);
    let delta_positions = events
        .iter()
        .enumerate()
        .filter(|(_, event)| event["type"] == "assistant.delta")
        .map(|(index, _)| index)
        .collect::<Vec<_>>();
    let terminal = events
        .iter()
        .position(|event| event["type"] == "run.completed")
        .unwrap();
    assert_eq!(delta_positions.len(), 2);
    assert!(delta_positions.iter().all(|index| *index < terminal));
    assert_eq!(events[delta_positions[0]]["payload"]["content"], "hello ");
    assert_eq!(events[delta_positions[1]]["payload"]["content"], "stream");
    assert_eq!(events[terminal]["payload"]["final_message"], "hello stream");
}

#[tokio::test]
async fn stdin_is_the_default_prompt_input() {
    let requests = Arc::new(Mutex::new(Vec::<Value>::new()));
    let router = Router::new()
        .route(
            "/v1/chat/completions",
            post(
                |State(requests): State<Arc<Mutex<Vec<Value>>>>, Json(body): Json<Value>| async move {
                    requests.lock().unwrap().push(body);
                    Json(json!({
                        "choices": [{"message": {"role": "assistant", "content": "stdin accepted"}}],
                        "usage": {"total_tokens": 3}
                    }))
                },
            ),
        )
        .with_state(Arc::clone(&requests));
    let (base_url, server) = serve(router).await;
    let journal = journal_path("stdin");
    let mut child = agent_command()
        .args([
            "--provider-base-url",
            &base_url,
            "--model",
            "fake-model",
            "--session-id",
            "headless-stdin",
            "--journal-path",
            &journal,
            "--output-format",
            "streaming-json",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"hello from stdin\n")
        .await
        .unwrap();
    let output = child.wait_with_output().await.unwrap();
    stop_server(server).await;

    assert!(
        output.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    let events = parse_lines(&output.stdout);
    assert_eq!(events.first().unwrap()["type"], "run.started");
    assert_eq!(events.last().unwrap()["type"], "run.completed");
    assert_eq!(
        events.last().unwrap()["payload"]["final_message"],
        "stdin accepted"
    );
    let requests = requests.lock().unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0]["messages"][0]["content"], "hello from stdin");
}

#[tokio::test]
async fn canonical_binary_selects_anthropic_wire_adapter() {
    let requests = Arc::new(Mutex::new(Vec::<Value>::new()));
    let router = Router::new()
        .route(
            "/v1/messages",
            post(
                |State(requests): State<Arc<Mutex<Vec<Value>>>>, Json(body): Json<Value>| async move {
                    requests.lock().unwrap().push(body);
                    Json(json!({
                        "content": [{"type": "text", "text": "anthropic cli"}],
                        "usage": {"input_tokens": 2, "output_tokens": 3}
                    }))
                },
            ),
        )
        .with_state(Arc::clone(&requests));
    let (base_url, server) = serve(router).await;
    let output = agent_command_for("claude-test")
        .args([
            "--prompt",
            "hello",
            "--provider-protocol",
            "anthropic",
            "--provider-base-url",
            &base_url,
            "--model",
            "claude-test",
            "--api-key-env",
            "HSM_TEST_ANTHROPIC_KEY",
        ])
        .env("HSM_TEST_ANTHROPIC_KEY", "test-key")
        .output()
        .await
        .unwrap();
    stop_server(server).await;

    assert!(
        output.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        parse_lines(&output.stdout).last().unwrap()["payload"]["final_message"],
        "anthropic cli"
    );
    assert_eq!(requests.lock().unwrap()[0]["model"], "claude-test");
}

#[tokio::test]
async fn canonical_binary_selects_keyless_local_http_adapter() {
    let router = Router::new().route(
        "/v1/chat/completions",
        post(|| async {
            Json(json!({
                "choices": [{"message": {"content": "local cli"}}]
            }))
        }),
    );
    let (base_url, server) = serve(router).await;
    let output = agent_command_for("local-test")
        .args([
            "--prompt",
            "hello",
            "--provider-protocol",
            "local-http",
            "--provider-base-url",
            &base_url,
            "--model",
            "local-test",
        ])
        .output()
        .await
        .unwrap();
    stop_server(server).await;

    assert!(
        output.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        parse_lines(&output.stdout).last().unwrap()["payload"]["final_message"],
        "local cli"
    );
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
        let output = agent_command()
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
    stop_server(server).await;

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
            agent_command()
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
    stop_server(server).await;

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
    let output = agent_command()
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
    stop_server(server).await;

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
    let output = agent_command()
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
async fn provider_run_without_host_binding_fails_closed() {
    let output = agent_command()
        .env_remove("HSM_AGENT_VERIFIED_HOST_MODEL_BINDING")
        .env_remove("HSM_ACP_VERIFIED_HOST_MODEL_BINDING")
        .args([
            "--prompt",
            "hello",
            "--provider-base-url",
            "http://127.0.0.1:1/v1",
            "--model",
            "fake-model",
            "--session-id",
            "headless-missing-binding",
        ])
        .output()
        .await
        .unwrap();

    assert!(!output.status.success());
    let events = parse_lines(&output.stdout);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["type"], "run.failed");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("HSM_AGENT_VERIFIED_HOST_MODEL_BINDING")
    );
}

#[tokio::test]
async fn malformed_cli_invocation_emits_one_typed_failure() {
    let output = agent_command()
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
