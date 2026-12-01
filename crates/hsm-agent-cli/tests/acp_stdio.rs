use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

use async_trait::async_trait;
use axum::{routing::post, Json, Router};
use hsm_agent_cli::{
    acp::{AcpAuthorization, AcpMethod, AcpRefusalFact, AcpScope},
    run_acp_stdio, AcpRefusalRecorder, AcpResumeAuthority, AcpServerConfig, HeadlessConfig,
};
use hsm_agent_runtime::resume::{
    CompactionCheckpoint, InMemoryResumeStore, PrincipalScope, ResumeClaim, ResumeClaimError,
    ResumeLeasePolicy, ResumeStore, ResumeStoreError, SessionCheckpoint, WorkspaceFingerprint,
};
use serde_json::{json, Value};
use tokio::io::{
    split, AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, ReadHalf, WriteHalf,
};

async fn serve_provider() -> (String, tokio::task::JoinHandle<()>) {
    let router = Router::new().route(
        "/v1/chat/completions",
        post(|| async {
            Json(json!({
                "choices": [{
                    "message": {"role": "assistant", "content": "ACP response is visible"}
                }]
            }))
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}/v1", listener.local_addr().unwrap());
    let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (base_url, task)
}

async fn serve_rejecting_provider() -> (String, tokio::task::JoinHandle<()>) {
    let router = Router::new().route(
        "/v1/chat/completions",
        post(|| async {
            (
                axum::http::StatusCode::PAYMENT_REQUIRED,
                Json(json!({
                    "error": {
                        "code": 402,
                        "message": "Insufficient credits",
                        "metadata": {"limit_source": "openrouter_credits"}
                    }
                })),
            )
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}/v1", listener.local_addr().unwrap());
    let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (base_url, task)
}

async fn serve_delayed_provider(delay: Duration) -> (String, tokio::task::JoinHandle<()>) {
    let router = Router::new().route(
        "/v1/chat/completions",
        post(move || async move {
            tokio::time::sleep(delay).await;
            Json(json!({
                "choices": [{
                    "message": {"role": "assistant", "content": "late response"}
                }]
            }))
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}/v1", listener.local_addr().unwrap());
    let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (base_url, task)
}

struct FailingRenewStore {
    inner: InMemoryResumeStore,
    lease_duration: Duration,
}

#[async_trait]
impl ResumeStore for FailingRenewStore {
    async fn save(
        &self,
        checkpoint: SessionCheckpoint,
        expected_generation: Option<u64>,
    ) -> Result<(), ResumeStoreError> {
        self.inner.save(checkpoint, expected_generation).await
    }

    async fn load(&self, session_id: &str) -> Result<Option<SessionCheckpoint>, ResumeStoreError> {
        self.inner.load(session_id).await
    }

    async fn claim(
        &self,
        session_id: &str,
        generation: u64,
        consumer_id: &str,
    ) -> Result<ResumeClaim, ResumeClaimError> {
        self.inner.claim(session_id, generation, consumer_id).await
    }

    async fn renew(&self, _claim: &ResumeClaim) -> Result<ResumeClaim, ResumeClaimError> {
        Err(ResumeClaimError::LeaseExpired)
    }

    async fn release(&self, claim: &ResumeClaim) -> Result<(), ResumeStoreError> {
        self.inner.release(claim).await
    }

    async fn complete(
        &self,
        claim: &ResumeClaim,
        checkpoint: SessionCheckpoint,
    ) -> Result<(), ResumeStoreError> {
        self.inner.complete(claim, checkpoint).await
    }

    fn lease_duration(&self) -> Duration {
        self.lease_duration
    }
}

/// The platform temporary directory with symlinks resolved (on macOS `/tmp` is
/// `/private/tmp`). The ACP workspace root must exist and be canonical.
fn workspace_root() -> String {
    std::env::temp_dir()
        .canonicalize()
        .expect("the temporary directory exists")
        .to_string_lossy()
        .into_owned()
}

fn journal_path() -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    std::env::temp_dir().join(format!(
        "hsm-agent-acp-stdio-{}-{nanos}.jsonl",
        std::process::id()
    ))
}

fn digest(byte: char) -> String {
    format!("sha256:{}", byte.to_string().repeat(64))
}

fn host_model_binding() -> Value {
    json!({
        "schema": "hsm.company_os.host_model_binding.v1",
        "provider": "openrouter",
        "model": "fake-model",
        "source": "company_adopted_fallback",
        "attestation": {
            "authority": "company_os",
            "reference": "company_active_model:fake-model"
        },
        "fallback_policy": "company_adopted",
        "fallback_reason": "explicit ACP test fallback",
        "requested_model": null,
        "effective_model": "fake-model"
    })
}

fn authorized_config(
    base_url: String,
    journal_path: PathBuf,
    resume_authority: Option<AcpResumeAuthority>,
) -> AcpServerConfig {
    AcpServerConfig {
        runtime: HeadlessConfig {
            provider_protocol: hsm_agent_cli::ProviderProtocol::OpenAiCompatible,
            provider_base_url: base_url,
            api_key: None,
            model: "fake-model".to_owned(),
            request_timeout: Duration::from_secs(2),
            max_attempts: 1,
            system_prompt: None,
            journal_path: Some(journal_path),
            host_model_binding: Some(host_model_binding()),
        },
        authorization: AcpAuthorization::verified(
            "00000000-0000-0000-0000-000000000001",
            "desktop-test-owner",
            [AcpScope::Tasks],
        )
        .unwrap(),
        agent_name: "hsm-agent-test".to_owned(),
        agent_version: "0.0.0-test".to_owned(),
        resume_authority,
        refusal_recorder: None,
    }
}

async fn send(writer: &mut WriteHalf<DuplexStream>, message: Value) {
    writer
        .write_all(message.to_string().as_bytes())
        .await
        .unwrap();
    writer.write_all(b"\n").await.unwrap();
    writer.flush().await.unwrap();
}

async fn receive(reader: &mut BufReader<ReadHalf<DuplexStream>>) -> Value {
    let mut line = String::new();
    tokio::time::timeout(Duration::from_secs(2), reader.read_line(&mut line))
        .await
        .expect("ACP response timed out")
        .expect("ACP response read failed");
    serde_json::from_str(&line).expect("ACP response must be JSON")
}

#[derive(Debug, Default)]
struct CapturingRefusalRecorder {
    facts: Mutex<Vec<AcpRefusalFact>>,
    fail: bool,
}

#[async_trait]
impl AcpRefusalRecorder for CapturingRefusalRecorder {
    async fn record(
        &self,
        _authorization: &AcpAuthorization,
        refusal: &AcpRefusalFact,
    ) -> anyhow::Result<()> {
        self.facts.lock().unwrap().push(refusal.clone());
        if self.fail {
            anyhow::bail!("injected refusal recorder failure");
        }
        Ok(())
    }
}

/// Receipt writes are detached from the JSON-RPC path, so tests wait for the
/// durable count instead of assuming ordering — then settle briefly and demand
/// the count is exact, so duplicate recordings still fail.
async fn wait_for_refusal_facts(recorder: &CapturingRefusalRecorder, expected: usize) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while recorder.facts.lock().unwrap().len() < expected {
        assert!(
            tokio::time::Instant::now() < deadline,
            "refusal receipts never became durable: have {}, want {expected}",
            recorder.facts.lock().unwrap().len(),
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(
        recorder.facts.lock().unwrap().len(),
        expected,
        "refusals must be recorded exactly once each",
    );
}

#[tokio::test]
async fn unauthorized_stdio_methods_preserve_protocol_and_record_refusals() {
    let journal_path = journal_path();
    let recorder = Arc::new(CapturingRefusalRecorder::default());
    let mut config = authorized_config(
        "http://127.0.0.1:1/v1".to_owned(),
        journal_path.clone(),
        None,
    );
    config.authorization = AcpAuthorization::deny_all();
    config.refusal_recorder = Some(recorder.clone());

    let (client, server) = tokio::io::duplex(16 * 1024);
    let (client_read, mut client_write) = split(client);
    let (server_read, server_write) = split(server);
    let mut client_read = BufReader::new(client_read);
    let acp = tokio::spawn(run_acp_stdio(
        config,
        BufReader::new(server_read),
        server_write,
    ));

    send(
        &mut client_write,
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":1}}),
    )
    .await;
    assert_eq!(receive(&mut client_read).await["id"], 1);
    send(
        &mut client_write,
        json!({"jsonrpc":"2.0","id":2,"method":"session/new","params":{"cwd":workspace_root()}}),
    )
    .await;
    let refused = receive(&mut client_read).await;
    assert_eq!(refused["error"]["code"], -32003);
    assert_eq!(
        refused["error"]["message"],
        "authorization required: verified principal lacks required scope company_os:tasks"
    );

    send(
        &mut client_write,
        json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":"unknown"}}),
    )
    .await;
    let mut unexpected = String::new();
    assert!(
        tokio::time::timeout(
            Duration::from_millis(75),
            client_read.read_line(&mut unexpected)
        )
        .await
        .is_err(),
        "unauthorized cancel must remain a JSON-RPC-silent notification: {unexpected}"
    );

    client_write.shutdown().await.unwrap();
    acp.await.unwrap().unwrap();
    wait_for_refusal_facts(&recorder, 2).await;
    let facts = recorder.facts.lock().unwrap();
    assert_eq!(facts.len(), 2);
    assert_eq!(facts[0].method, AcpMethod::SessionNew);
    assert_eq!(facts[1].method, AcpMethod::SessionCancel);
    for fact in facts.iter() {
        assert_eq!(fact.action, "delegation_refused");
        assert_eq!(fact.reason, "delegation_required");
        assert_eq!(fact.required_scope, Some(AcpScope::Tasks));
    }
    drop(facts);
    let _ = std::fs::remove_file(journal_path);
}

#[tokio::test]
async fn second_acp_server_on_a_locked_journal_fails_fast_instead_of_hanging() {
    // An ACP server keeps its provider journal locked for its whole lifetime,
    // so a second server on the same path must refuse at startup. Waiting for
    // the lock would stall the host's session forever with no diagnostic.
    let journal_path = journal_path();
    let holder = std::fs::OpenOptions::new()
        .create(true)
        .read(true)
        .append(true)
        .open(&journal_path)
        .unwrap();
    holder.lock().unwrap();

    let (_client, server) = tokio::io::duplex(16 * 1024);
    let (server_read, server_write) = split(server);
    let second = tokio::time::timeout(
        Duration::from_secs(5),
        run_acp_stdio(
            authorized_config(
                "http://127.0.0.1:1/v1".to_owned(),
                journal_path.clone(),
                None,
            ),
            BufReader::new(server_read),
            server_write,
        ),
    )
    .await;
    // Release before asserting so a blocked open can finish and the runtime
    // shuts down even when this test is red.
    drop(holder);

    let error = match second {
        Err(_) => panic!("ACP server waited on a journal another process holds"),
        Ok(Ok(())) => panic!("ACP server started on a journal another process holds"),
        Ok(Err(error)) => format!("{error:#}"),
    };
    assert!(
        error.contains(&journal_path.display().to_string()) && error.contains("locked"),
        "refusal must name the locked journal path: {error}"
    );
    let _ = std::fs::remove_file(journal_path);
}

#[tokio::test]
async fn refusal_recorder_failure_cannot_change_the_stdio_refusal() {
    let journal_path = journal_path();
    let recorder = Arc::new(CapturingRefusalRecorder {
        facts: Mutex::new(Vec::new()),
        fail: true,
    });
    let mut config = authorized_config(
        "http://127.0.0.1:1/v1".to_owned(),
        journal_path.clone(),
        None,
    );
    config.authorization = AcpAuthorization::deny_all();
    config.refusal_recorder = Some(recorder.clone());

    let (client, server) = tokio::io::duplex(16 * 1024);
    let (client_read, mut client_write) = split(client);
    let (server_read, server_write) = split(server);
    let mut client_read = BufReader::new(client_read);
    let acp = tokio::spawn(run_acp_stdio(
        config,
        BufReader::new(server_read),
        server_write,
    ));
    send(
        &mut client_write,
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":1}}),
    )
    .await;
    let _ = receive(&mut client_read).await;
    send(
        &mut client_write,
        json!({"jsonrpc":"2.0","id":2,"method":"session/new","params":{"cwd":workspace_root()}}),
    )
    .await;
    let refused = receive(&mut client_read).await;
    assert_eq!(refused["error"]["code"], -32003);
    wait_for_refusal_facts(&recorder, 1).await;

    client_write.shutdown().await.unwrap();
    acp.await.unwrap().unwrap();
    let _ = std::fs::remove_file(journal_path);
}

#[tokio::test]
async fn missing_resume_checkpoint_refuses_load_and_records_the_typed_reason() {
    let journal_path = journal_path();
    let workspace = WorkspaceFingerprint {
        git_head: "test-head".into(),
        dirty_paths: Vec::new(),
        worktree_id: "test-worktree".into(),
        digest: digest('a'),
    };
    let authority = AcpResumeAuthority::new(
        Arc::new(InMemoryResumeStore::default()),
        workspace_root(),
        workspace,
        digest('b'),
    )
    .unwrap();
    let recorder = Arc::new(CapturingRefusalRecorder::default());
    let mut config = authorized_config(
        "http://127.0.0.1:1/v1".to_owned(),
        journal_path.clone(),
        Some(authority),
    );
    config.refusal_recorder = Some(recorder.clone());
    let (client, server) = tokio::io::duplex(16 * 1024);
    let (client_read, mut client_write) = split(client);
    let (server_read, server_write) = split(server);
    let mut client_read = BufReader::new(client_read);
    let acp = tokio::spawn(run_acp_stdio(
        config,
        BufReader::new(server_read),
        server_write,
    ));
    send(
        &mut client_write,
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":1}}),
    )
    .await;
    let _ = receive(&mut client_read).await;
    send(
        &mut client_write,
        json!({
            "jsonrpc":"2.0","id":2,"method":"session/load",
            "params":{"sessionId":"missing-session","cwd":workspace_root()}
        }),
    )
    .await;
    let refused = receive(&mut client_read).await;
    assert_eq!(refused["error"]["code"], -32005);

    client_write.shutdown().await.unwrap();
    acp.await.unwrap().unwrap();
    wait_for_refusal_facts(&recorder, 1).await;
    let facts = recorder.facts.lock().unwrap();
    assert_eq!(facts.len(), 1);
    assert_eq!(facts[0].method, AcpMethod::SessionLoad);
    assert_eq!(facts[0].action, "acp_dispatch_refused");
    assert_eq!(facts[0].reason, "resume_checkpoint_not_found");
    assert_eq!(facts[0].session_id.as_deref(), Some("missing-session"));
    drop(facts);
    let _ = std::fs::remove_file(journal_path);
}

#[tokio::test]
async fn authorized_prompt_emits_final_provider_message_before_terminal() {
    let (base_url, provider) = serve_provider().await;
    let journal_path = journal_path();
    let config = AcpServerConfig {
        runtime: HeadlessConfig {
            provider_protocol: hsm_agent_cli::ProviderProtocol::OpenAiCompatible,
            provider_base_url: base_url,
            api_key: None,
            model: "fake-model".to_owned(),
            request_timeout: Duration::from_secs(2),
            max_attempts: 1,
            system_prompt: None,
            journal_path: Some(journal_path.clone()),
            host_model_binding: Some(json!({
                "schema": "hsm.company_os.host_model_binding.v1",
                "provider": "openrouter",
                "model": "fake-model",
                "source": "company_adopted_fallback",
                "attestation": {
                    "authority": "company_os",
                    "reference": "company_active_model:fake-model"
                },
                "fallback_policy": "company_adopted",
                "fallback_reason": "explicit ACP test fallback",
                "requested_model": null,
                "effective_model": "fake-model"
            })),
        },
        authorization: AcpAuthorization::verified(
            "00000000-0000-0000-0000-000000000001",
            "desktop-test-owner",
            [AcpScope::Tasks],
        )
        .unwrap(),
        agent_name: "hsm-agent-test".to_owned(),
        agent_version: "0.0.0-test".to_owned(),
        resume_authority: None,
        refusal_recorder: None,
    };

    let (client, server) = tokio::io::duplex(64 * 1024);
    let (client_read, mut client_write) = split(client);
    let (server_read, server_write) = split(server);
    let mut client_read = BufReader::new(client_read);
    let acp = tokio::spawn(run_acp_stdio(
        config,
        BufReader::new(server_read),
        server_write,
    ));

    send(
        &mut client_write,
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":1}}),
    )
    .await;
    assert_eq!(receive(&mut client_read).await["id"], 1);

    send(
        &mut client_write,
        json!({"jsonrpc":"2.0","id":2,"method":"session/new","params":{"cwd":workspace_root()}}),
    )
    .await;
    let new_session = receive(&mut client_read).await;
    let session_id = new_session["result"]["sessionId"]
        .as_str()
        .unwrap()
        .to_owned();

    send(
        &mut client_write,
        json!({
            "jsonrpc":"2.0",
            "id":3,
            "method":"session/prompt",
            "params":{
                "sessionId":session_id,
                "prompt":[{"type":"text","text":"Say hello"}]
            }
        }),
    )
    .await;

    let mut updates = Vec::new();
    let terminal = loop {
        let message = receive(&mut client_read).await;
        if message["id"] == 3 {
            break message;
        }
        updates.push(message);
    };

    assert_eq!(terminal["result"]["stopReason"], "end_turn");
    assert!(updates.iter().any(|message| {
        message["method"] == "session/update"
            && message["params"]["update"]["sessionUpdate"] == "agent_message_chunk"
            && message["params"]["update"]["content"]["text"] == "ACP response is visible"
    }));

    client_write.shutdown().await.unwrap();
    acp.await.unwrap().unwrap();
    provider.abort();
    let _ = std::fs::remove_file(journal_path);
}

#[tokio::test]
async fn provider_rejection_is_preserved_as_a_sanitized_acp_error() {
    let (base_url, provider) = serve_rejecting_provider().await;
    let journal_path = journal_path();
    let config = AcpServerConfig {
        runtime: HeadlessConfig {
            provider_protocol: hsm_agent_cli::ProviderProtocol::OpenAiCompatible,
            provider_base_url: base_url,
            api_key: None,
            model: "fake-model".to_owned(),
            request_timeout: Duration::from_secs(2),
            max_attempts: 1,
            system_prompt: None,
            journal_path: Some(journal_path.clone()),
            host_model_binding: Some(json!({
                "schema": "hsm.company_os.host_model_binding.v1",
                "provider": "openrouter",
                "model": "fake-model",
                "source": "company_adopted_fallback",
                "attestation": {
                    "authority": "company_os",
                    "reference": "company_active_model:fake-model"
                },
                "fallback_policy": "company_adopted",
                "fallback_reason": "explicit ACP test fallback",
                "requested_model": null,
                "effective_model": "fake-model"
            })),
        },
        authorization: AcpAuthorization::verified(
            "00000000-0000-0000-0000-000000000001",
            "desktop-test-owner",
            [AcpScope::Tasks],
        )
        .unwrap(),
        agent_name: "hsm-agent-test".to_owned(),
        agent_version: "0.0.0-test".to_owned(),
        resume_authority: None,
        refusal_recorder: None,
    };

    let (client, server) = tokio::io::duplex(64 * 1024);
    let (client_read, mut client_write) = split(client);
    let (server_read, server_write) = split(server);
    let mut client_read = BufReader::new(client_read);
    let acp = tokio::spawn(run_acp_stdio(
        config,
        BufReader::new(server_read),
        server_write,
    ));

    send(
        &mut client_write,
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":1}}),
    )
    .await;
    assert_eq!(receive(&mut client_read).await["id"], 1);
    send(
        &mut client_write,
        json!({"jsonrpc":"2.0","id":2,"method":"session/new","params":{"cwd":workspace_root()}}),
    )
    .await;
    let new_session = receive(&mut client_read).await;
    let session_id = new_session["result"]["sessionId"].as_str().unwrap();
    send(
        &mut client_write,
        json!({
            "jsonrpc":"2.0",
            "id":3,
            "method":"session/prompt",
            "params":{
                "sessionId":session_id,
                "prompt":[{"type":"text","text":"Say hello"}]
            }
        }),
    )
    .await;

    let terminal = loop {
        let message = receive(&mut client_read).await;
        if message["id"] == 3 {
            break message;
        }
    };
    let error = terminal["error"]["message"].as_str().unwrap_or_default();
    assert!(
        error.contains("402"),
        "actual provider status was lost: {terminal}"
    );
    assert!(
        error.contains("Insufficient credits"),
        "actual provider reason was lost: {terminal}"
    );
    assert!(
        terminal.get("result").is_none(),
        "failure was mislabeled as a stop reason"
    );

    client_write.shutdown().await.unwrap();
    acp.await.unwrap().unwrap();
    provider.abort();
    let _ = std::fs::remove_file(journal_path);
}

#[tokio::test]
async fn stdio_session_load_restores_and_atomically_advances_a_durable_checkpoint() {
    let (base_url, provider) = serve_provider().await;
    let journal_path = journal_path();
    let store = Arc::new(InMemoryResumeStore::with_lease_policy(
        ResumeLeasePolicy::new(Duration::from_millis(90)).unwrap(),
    ));
    let authority = AcpResumeAuthority::new(
        store.clone(),
        workspace_root(),
        WorkspaceFingerprint {
            git_head: "test-head".into(),
            dirty_paths: Vec::new(),
            worktree_id: "test-worktree".into(),
            digest: digest('a'),
        },
        digest('b'),
    )
    .unwrap();
    let config = authorized_config(base_url, journal_path.clone(), Some(authority));

    let (client, server) = tokio::io::duplex(64 * 1024);
    let (client_read, mut client_write) = split(client);
    let (server_read, server_write) = split(server);
    let mut client_read = BufReader::new(client_read);
    let acp = tokio::spawn(run_acp_stdio(
        config.clone(),
        BufReader::new(server_read),
        server_write,
    ));
    send(
        &mut client_write,
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":1}}),
    )
    .await;
    assert_eq!(
        receive(&mut client_read).await["result"]["agentCapabilities"]["loadSession"],
        true
    );
    send(
        &mut client_write,
        json!({"jsonrpc":"2.0","id":2,"method":"session/new","params":{"cwd":workspace_root()}}),
    )
    .await;
    let created = receive(&mut client_read).await;
    let session_id = created["result"]["sessionId"]
        .as_str()
        .unwrap_or_else(|| panic!("unexpected session/new response: {created}"))
        .to_owned();
    send(
        &mut client_write,
        json!({
            "jsonrpc":"2.0","id":3,"method":"session/prompt",
            "params":{"sessionId":session_id,"prompt":[{"type":"text","text":"first"}]}
        }),
    )
    .await;
    loop {
        let message = receive(&mut client_read).await;
        if message["id"] == 3 {
            assert_eq!(message["result"]["stopReason"], "end_turn");
            break;
        }
    }
    client_write.shutdown().await.unwrap();
    acp.await.unwrap().unwrap();
    let first = store.load(&session_id).await.unwrap().unwrap();
    assert_eq!(first.generation, 1);

    let (client, server) = tokio::io::duplex(64 * 1024);
    let (client_read, mut client_write) = split(client);
    let (server_read, server_write) = split(server);
    let mut client_read = BufReader::new(client_read);
    let acp = tokio::spawn(run_acp_stdio(
        config,
        BufReader::new(server_read),
        server_write,
    ));
    send(
        &mut client_write,
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":1}}),
    )
    .await;
    let _ = receive(&mut client_read).await;
    send(
        &mut client_write,
        json!({
            "jsonrpc":"2.0","id":2,"method":"session/load",
            "params":{"sessionId":session_id,"cwd":workspace_root()}
        }),
    )
    .await;
    let loaded = receive(&mut client_read).await;
    assert_eq!(
        loaded["result"]["_hsm"]["generation"], 1,
        "unexpected session/load response: {loaded}"
    );
    tokio::time::sleep(Duration::from_millis(220)).await;
    assert!(matches!(
        store
            .claim(&session_id, 1, "foreign-worker")
            .await
            .unwrap_err(),
        ResumeClaimError::AlreadyClaimed { .. }
    ));
    send(
        &mut client_write,
        json!({
            "jsonrpc":"2.0","id":3,"method":"session/prompt",
            "params":{"sessionId":session_id,"prompt":[{"type":"text","text":"second"}]}
        }),
    )
    .await;
    loop {
        let message = receive(&mut client_read).await;
        if message["id"] == 3 {
            assert_eq!(message["result"]["stopReason"], "end_turn");
            break;
        }
    }
    client_write.shutdown().await.unwrap();
    acp.await.unwrap().unwrap();

    let second = store.load(&session_id).await.unwrap().unwrap();
    assert_eq!(second.generation, 2);
    assert!(second.transcript.starts_with(&first.transcript));
    assert!(second.transcript.len() > first.transcript.len());
    provider.abort();
    let _ = std::fs::remove_file(journal_path);
}

#[tokio::test]
async fn stdio_long_turn_stops_and_retires_the_session_when_lease_renewal_is_lost() {
    let (base_url, provider) = serve_delayed_provider(Duration::from_millis(250)).await;
    let journal_path = journal_path();
    let workspace = WorkspaceFingerprint {
        git_head: "test-head".into(),
        dirty_paths: Vec::new(),
        worktree_id: "test-worktree".into(),
        digest: digest('a'),
    };
    let store = Arc::new(FailingRenewStore {
        inner: InMemoryResumeStore::default(),
        lease_duration: Duration::from_millis(60),
    });
    let checkpoint = SessionCheckpoint::new(
        "session-lease-loss",
        Vec::new(),
        0,
        workspace.clone(),
        PrincipalScope {
            company_id: "00000000-0000-0000-0000-000000000001".into(),
            principal: "desktop-test-owner".into(),
            capabilities: vec![AcpScope::Tasks.slug().into()],
        },
        digest('b'),
        CompactionCheckpoint {
            generation: 0,
            source_item_count: 0,
            retained_item_count: 0,
            dropped_digest:
                "sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855".into(),
            recall_artifacts: Vec::new(),
        },
        Vec::new(),
    )
    .unwrap();
    store.save(checkpoint, None).await.unwrap();
    let authority =
        AcpResumeAuthority::new(store, workspace_root(), workspace, digest('b')).unwrap();
    let recorder = Arc::new(CapturingRefusalRecorder::default());
    let mut config = authorized_config(base_url, journal_path.clone(), Some(authority));
    config.refusal_recorder = Some(recorder.clone());
    let (client, server) = tokio::io::duplex(64 * 1024);
    let (client_read, mut client_write) = split(client);
    let (server_read, server_write) = split(server);
    let mut client_read = BufReader::new(client_read);
    let acp = tokio::spawn(run_acp_stdio(
        config,
        BufReader::new(server_read),
        server_write,
    ));

    send(
        &mut client_write,
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":1}}),
    )
    .await;
    let _ = receive(&mut client_read).await;
    send(
        &mut client_write,
        json!({
            "jsonrpc":"2.0","id":2,"method":"session/load",
            "params":{"sessionId":"session-lease-loss","cwd":workspace_root()}
        }),
    )
    .await;
    let loaded = receive(&mut client_read).await;
    assert_eq!(
        loaded["result"]["sessionId"], "session-lease-loss",
        "unexpected session/load response: {loaded}"
    );
    send(
        &mut client_write,
        json!({
            "jsonrpc":"2.0","id":3,"method":"session/prompt",
            "params":{"sessionId":"session-lease-loss","prompt":[{"type":"text","text":"continue"}]}
        }),
    )
    .await;
    let terminal = loop {
        let message = receive(&mut client_read).await;
        if message["id"] == 3 {
            break message;
        }
    };
    assert!(
        terminal["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("durable resume lease lost"),
        "unexpected terminal after lease loss: {terminal}"
    );
    send(
        &mut client_write,
        json!({
            "jsonrpc":"2.0","id":4,"method":"session/prompt",
            "params":{"sessionId":"session-lease-loss","prompt":[{"type":"text","text":"retry"}]}
        }),
    )
    .await;
    let retired = receive(&mut client_read).await;
    assert!(
        retired["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("unknown session"),
        "lost-lease session remained usable: {retired}"
    );

    client_write.shutdown().await.unwrap();
    acp.await.unwrap().unwrap();
    wait_for_refusal_facts(&recorder, 1).await;
    let facts = recorder.facts.lock().unwrap();
    assert_eq!(
        facts.len(),
        1,
        "lease refusal must be recorded exactly once"
    );
    assert_eq!(facts[0].method, AcpMethod::SessionPrompt);
    assert_eq!(facts[0].action, "acp_dispatch_refused");
    assert_eq!(facts[0].reason, "resume_lease_expired");
    assert_eq!(facts[0].session_id.as_deref(), Some("session-lease-loss"));
    drop(facts);
    provider.abort();
    let _ = std::fs::remove_file(journal_path);
}
