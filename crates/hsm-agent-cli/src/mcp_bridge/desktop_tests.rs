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
