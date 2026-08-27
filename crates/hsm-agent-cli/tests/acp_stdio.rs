use std::{path::PathBuf, time::Duration};

use axum::{routing::post, Json, Router};
use hsm_agent_cli::{
    acp::{AcpAuthorization, AcpScope},
    run_acp_stdio, AcpServerConfig, HeadlessConfig,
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
        json!({"jsonrpc":"2.0","id":2,"method":"session/new","params":{"cwd":"/private/tmp"}}),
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
        json!({"jsonrpc":"2.0","id":2,"method":"session/new","params":{"cwd":"/private/tmp"}}),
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
