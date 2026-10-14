//! Exercise real stdio framing against a fake external MCP process. Assertions
//! observe the advertised tools and dispatch results, not internal call counts.
use super::*;
use serde_json::json;
use std::{os::unix::fs::PermissionsExt, path::PathBuf};

struct Fixture {
    dir: PathBuf,
    executable: String,
}
impl Fixture {
    fn new() -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let sequence = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let suffix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "hsm-desktop-mcp-{}-{suffix}-{sequence}",
            std::process::id()
        ));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("broker");
        std::fs::write(&path, r#"#!/usr/bin/env python3
import json, os, sys
surface = os.environ['COMPANY_OS_BROKER_MCP_SURFACE']
with open(os.path.join(os.path.dirname(__file__), 'started'), 'a') as file:
    file.write(surface + '\n')
for line in sys.stdin:
    request = json.loads(line)
    if 'id' not in request: continue
    method = request['method']
    if method == 'initialize':
        result = {'protocolVersion':'2025-06-18','capabilities':{'tools':{}},'serverInfo':{'name':'fixture','version':'1'}}
    elif method == 'tools/list':
        result = {'tools':[{'name':name,'description':name,'inputSchema':{'type':'object'}} for name in ['company_os_health','company_os_desktop_observe','company_os_desktop_computer']]}
    elif method == 'tools/call':
        if request['params'].get('arguments', {}).get('fail_transport'):
            sys.exit(0)
        result = {'content':[{'type':'text','text':surface + ':' + str(os.getpid()) + ':' + request['params']['name']}], 'isError':False}
        if request['params'].get('arguments', {}).get('fixture_large_output'):
            with open(os.path.join(os.path.dirname(__file__), 'large-output')) as file:
                result['content'] = [{'type':'text','text':file.read()}]
        if surface == 'desktop': result['content'].append({'type':'image','mimeType':'image/png','data':'aGVsbG8='})
    else: raise RuntimeError(method)
    print(json.dumps({'jsonrpc':'2.0','id':request['id'],'result':result}), flush=True)
"#).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        Self {
            executable: path.to_str().unwrap().into(),
            dir,
        }
    }
    fn started(&self) -> String {
        std::fs::read_to_string(self.dir.join("started")).unwrap_or_default()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

// Own and join the fixture children before ending each asynchronous test.
async fn close(catalog: &McpToolCatalog) {
    for spec in catalog.tools.iter() {
        let mut connection = spec.bridge.lock().await;
        let _ = connection._child.kill().await;
        let _ = connection._child.wait().await;
    }
}

#[tokio::test]
async fn desktop_bridge_dispatches_to_separate_granted_processes() {
    let fixture = Fixture::new();
    let allowed =
        parse_allowlist("company_os_health,company_os_desktop_observe,company_os_desktop_computer")
            .unwrap();
    let catalog = McpToolCatalog::connect(&fixture.executable, &allowed)
        .await
        .unwrap();
    let tools = catalog.build_tools().unwrap();
    let mut results = Vec::new();
    for name in ["company_os_health", "company_os_desktop_computer"] {
        let result = tools
            .get(name)
            .unwrap()
            .execute(
                ToolInput::function(&json!({})).unwrap(),
                ToolContext {
                    session_id: "fixture",
                    call_id: name,
                },
            )
            .await;
        results.push(result);
    }
    close(&catalog).await;
    assert!(results.iter().all(|result| result.success()));
    let first: Vec<_> = results[0].output.split(':').collect();
    let second: Vec<_> = results[1].output.split(':').collect();
    assert_eq!(first[0], "company");
    assert_eq!(second[0], "desktop");
    assert_ne!(
        first[1], second[1],
        "surfaces must run in separate broker processes"
    );
}

#[tokio::test]
async fn desktop_bridge_does_not_launch_or_advertise_without_grant() {
    let fixture = Fixture::new();
    let catalog = McpToolCatalog::connect(&fixture.executable, &["company_os_health".into()])
        .await
        .unwrap();
    let tools = catalog.build_tools().unwrap();
    close(&catalog).await;
    assert_eq!(
        tools
            .definitions()
            .iter()
            .map(|tool| tool.name.as_str())
            .collect::<Vec<_>>(),
        vec!["company_os_health"]
    );
    assert_eq!(fixture.started(), "company\n");
}

#[tokio::test]
async fn desktop_bridge_rejects_partial_grant_before_spawning() {
    let fixture = Fixture::new();
    let result = McpToolCatalog::connect(
        &fixture.executable,
        &[
            "company_os_health".into(),
            "company_os_desktop_observe".into(),
        ],
    )
    .await;
    assert!(
        matches!(result, Err(McpBridgeError::Configuration(message)) if message.contains("both signed desktop tools"))
    );
    assert!(fixture.started().is_empty());
}

#[tokio::test]
async fn desktop_bridge_marks_screenshots_unavailable_to_text_only_provider() {
    let fixture = Fixture::new();
    let catalog = McpToolCatalog::connect(
        &fixture.executable,
        &[
            "company_os_desktop_observe".into(),
            "company_os_desktop_computer".into(),
        ],
    )
    .await
    .unwrap();
    let tools = catalog.build_tools().unwrap();
    let result = tools
        .get("company_os_desktop_observe")
        .unwrap()
        .execute(
            ToolInput::function(&json!({})).unwrap(),
            ToolContext {
                session_id: "fixture",
                call_id: "observe",
            },
        )
        .await;
    close(&catalog).await;
    assert!(result.success());
    assert!(result.output.contains("Screenshot unavailable"));
    assert!(result.output.contains("do not guess screen coordinates"));
    assert!(
        !result.output.contains("aGVsbG8="),
        "image bytes must not masquerade as readable screenshot content"
    );
}

#[tokio::test]
async fn post_dispatch_transport_failure_requires_reconciliation() {
    let fixture = Fixture::new();
    let catalog = McpToolCatalog::connect(&fixture.executable, &["company_os_health".into()])
        .await
        .unwrap();
    let tools = catalog.build_tools().unwrap();
    let result = tools
        .get("company_os_health")
        .unwrap()
        .execute(
            ToolInput::function(&json!({"fail_transport": true})).unwrap(),
            ToolContext {
                session_id: "fixture",
                call_id: "transport-failure",
            },
        )
        .await;
    close(&catalog).await;
    assert!(result.requires_reconciliation());
    assert_eq!(result.outcome, hsm_agent_tools::ToolOutcome::Unknown);
}

#[tokio::test]
async fn native_acp_pilot_advertises_scoped_original_output_recall() {
    use axum::{routing::post, Json, Router};
    use hsm_agent_provider_http::{HttpModel, OpenAiCompatibleConfig, OpenAiCompatibleModel};
    use hsm_agent_runtime::{RuntimeSession, RuntimeSurface};
    use hsm_agent_transport::{DurableTurnCursor, ProviderTurnExecutor, RecoveryCapability};
    use std::fs::OpenOptions;

    let fixture = Fixture::new();
    let catalog = McpToolCatalog::connect(&fixture.executable, &["company_os_health".into()])
        .await
        .unwrap();
    let seen = Arc::new(std::sync::Mutex::new(None));
    let capture = seen.clone();
    let stage = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let router = Router::new().route(
        "/v1/chat/completions",
        post(move |Json(request): Json<Value>| {
            let capture = capture.clone();
            let stage = stage.clone();
            async move {
                *capture.lock().unwrap() = Some(request);
                let message = if stage.fetch_add(1, std::sync::atomic::Ordering::Relaxed) == 0 {
                    json!({"role":"assistant","content":"","tool_calls":[{"id":"discover","type":"function","function":{"name":"tool_search","arguments":json!({"query":"company health recall original tool output","limit":8}).to_string()}}]})
                } else {
                    json!({"role":"assistant","content":"done"})
                };
                Json(json!({"choices":[{"message":message}]}))
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}/v1", listener.local_addr().unwrap());
    let provider = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let journal_path = fixture.dir.join("provider.jsonl");
    let journal = Arc::new(
        OpenOptions::new()
            .create_new(true)
            .read(true)
            .append(true)
            .open(&journal_path)
            .unwrap(),
    );
    let config = crate::HeadlessConfig {
        provider_protocol: crate::ProviderProtocol::OpenAiCompatible,
        provider_base_url: base_url.clone(),
        api_key: None,
        model: "fixture".into(),
        request_timeout: Duration::from_secs(2),
        max_attempts: 1,
        system_prompt: None,
        journal_path: Some(journal_path),
        host_model_binding: None,
    };
    let model = OpenAiCompatibleModel::new(OpenAiCompatibleConfig::new(
        base_url,
        "fixture",
        Duration::from_secs(2),
    ))
    .unwrap();
    let executor = ProviderTurnExecutor::new(
        HttpModel::OpenAiCompatible(model),
        RecoveryCapability::ReconcileOnly,
        DurableTurnCursor::fresh(),
    );
    let executor = crate::compression::install(executor, &config, &catalog, journal, true).unwrap();
    let mut runtime =
        RuntimeSession::new(RuntimeSurface::ProtocolAdapter, "native-pilot", executor).unwrap();
    let result = runtime.run_turn("investigate timeout", |_| Ok(())).await;
    provider.abort();
    let _ = provider.await;
    close(&catalog).await;
    assert!(result.unwrap().is_success());
    let request = seen.lock().unwrap().clone().unwrap();
    let names: Vec<_> = request["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|tool| tool["function"]["name"].as_str())
        .collect();
    assert!(names.contains(&"company_os_health"));
    assert!(
        names.contains(&"recall_tool_output"),
        "native ACP model must receive a recall tool definition"
    );
}

#[tokio::test]
async fn native_acp_pilot_compresses_for_goal_then_recalls_original_through_journal() {
    use axum::{routing::post, Json, Router};
    use hsm_agent_provider_http::{HttpModel, OpenAiCompatibleConfig, OpenAiCompatibleModel};
    use hsm_agent_runtime::{RuntimeSession, RuntimeSurface};
    use hsm_agent_transport::{DurableTurnCursor, ProviderTurnExecutor, RecoveryCapability};
    use std::fs::OpenOptions;

    let fixture = Fixture::new();
    let goal_line = "amber_owner = retry_supervisor;";
    let source = format!(
        "{}\n{goal_line}\n{}",
        "unrelated background material\n".repeat(700),
        "unrelated background material\n".repeat(700)
    );
    std::fs::write(fixture.dir.join("large-output"), &source).unwrap();
    let offset = source.find(goal_line).unwrap();
    let catalog = McpToolCatalog::connect(&fixture.executable, &["company_os_health".into()])
        .await
        .unwrap();
    let seen = Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
    let capture = seen.clone();
    let router = Router::new().route("/v1/chat/completions", post(move |Json(request): Json<Value>| {
        let capture = capture.clone();
        async move {
            let stage = {
                let mut requests = capture.lock().unwrap();
                let stage = requests.len();
                requests.push(request.clone());
                stage
            };
            let call = match stage {
                0 => Some(json!({"id":"discover","type":"function","function":{"name":"tool_search","arguments":json!({"query":"company health recall original tool output","limit":8}).to_string()}})),
                1 => Some(json!({"id":"native-source","type":"function","function":{"name":"company_os_health","arguments":json!({"fixture_large_output":true}).to_string()}})),
                2 => request["messages"].as_array().and_then(|messages| messages.iter().find(|message| message["tool_call_id"] == "native-source"))
                    .and_then(|message| message["content"].as_str())
                    .and_then(|content| serde_json::from_str::<Value>(content).ok())
                    .filter(|receipt| receipt["locator"].is_string())
                    .map(|receipt| json!({"id":"native-recall","type":"function","function":{"name":"recall_tool_output","arguments":json!({"locator":receipt["locator"],"expected_digest":receipt["source_digest"],"offset_bytes":offset,"max_bytes":goal_line.len()}).to_string()}})),
                _ => None,
            };
            let message = match call {
                Some(call) => json!({"role":"assistant","content":"","tool_calls":[call]}),
                None => json!({"role":"assistant","content":"done"}),
            };
            Json(json!({"choices":[{"message":message}]}))
        }
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}/v1", listener.local_addr().unwrap());
    let provider = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let journal_path = fixture.dir.join("provider.jsonl");
    let journal = Arc::new(
        OpenOptions::new()
            .create_new(true)
            .read(true)
            .append(true)
            .open(&journal_path)
            .unwrap(),
    );
    let config = crate::HeadlessConfig {
        provider_protocol: crate::ProviderProtocol::OpenAiCompatible,
        provider_base_url: base_url.clone(),
        api_key: None,
        model: "fixture".into(),
        request_timeout: Duration::from_secs(2),
        max_attempts: 1,
        system_prompt: None,
        journal_path: Some(journal_path.clone()),
        host_model_binding: None,
    };
    let model = OpenAiCompatibleModel::new(OpenAiCompatibleConfig::new(
        base_url,
        "fixture",
        Duration::from_secs(2),
    ))
    .unwrap();
    let executor = ProviderTurnExecutor::new(
        HttpModel::OpenAiCompatible(model),
        RecoveryCapability::ReconcileOnly,
        DurableTurnCursor::fresh(),
    );
    let executor = crate::compression::install(executor, &config, &catalog, journal, true).unwrap();
    let mut runtime =
        RuntimeSession::new(RuntimeSurface::ProtocolAdapter, "native-pilot", executor).unwrap();
    let result = runtime.run_turn("Find the amber_owner", |_| Ok(())).await;
    provider.abort();
    let _ = provider.await;
    close(&catalog).await;
    assert!(result.unwrap().is_success());
    let requests = seen.lock().unwrap();
    let compressed = requests[2]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|message| message["tool_call_id"] == "native-source")
        .unwrap()["content"]
        .as_str()
        .unwrap();
    let receipt: Value =
        serde_json::from_str(compressed).expect("native observation must be a verified receipt");
    assert_eq!(receipt["reducer"], "task_aware_exact_line_v1");
    assert!(receipt["exact_quotes"]
        .as_array()
        .unwrap()
        .iter()
        .any(|quote| quote == goal_line));
    assert!(compressed.len() < source.len() / 4);
    assert_eq!(
        requests.len(),
        4,
        "recall must complete a second tool cycle"
    );
    let recalled = requests[3]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|message| message["tool_call_id"] == "native-recall")
        .unwrap()["content"]
        .as_str()
        .unwrap();
    let page: Value = serde_json::from_str(recalled).unwrap();
    assert_eq!(
        page["content"], goal_line,
        "recall must return the original omitted bytes"
    );
    let records: Vec<Value> = std::fs::read_to_string(journal_path)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert!(records
        .iter()
        .any(|record| record["kind"] == "mcp_tool_admitted"
            && record["tool"] == "recall_tool_output"));
    assert!(records
        .iter()
        .any(|record| record["kind"] == "mcp_tool_completed"
            && record["tool"] == "recall_tool_output"));
}
