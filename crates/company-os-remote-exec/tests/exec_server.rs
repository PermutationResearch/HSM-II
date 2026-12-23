//! Exec server boundary: who may call it, what it will run, and that a
//! sandbox does not outlive its owner.

#![cfg(unix)]

mod common;

use common::{Run, HOST_SIGNING_KEY, OTHER_SIGNING_KEY};
use company_os_remote_exec::{ExecRequest, SandboxClient, SandboxEndpoint};
use uuid::Uuid;

fn workspace(sandbox: &dyn company_os_remote_exec::Sandbox) -> String {
    sandbox.workspace_root().display().to_string()
}

#[test]
fn grant_for_another_run_is_refused() {
    let run = Run::new();
    let sandbox = run.provision();
    let grant = run.grant(&HOST_SIGNING_KEY, Uuid::new_v4(), &workspace(&*sandbox));
    let (status, body) = SandboxClient::new(sandbox.endpoint(), &grant)
        .raw("GET", "/v1/health", &[])
        .expect("request");
    assert_eq!(status, 403, "{}", String::from_utf8_lossy(&body));
}

#[test]
fn grant_signed_by_another_key_is_refused() {
    let run = Run::new();
    let sandbox = run.provision();
    let grant = run.grant(&OTHER_SIGNING_KEY, run.run_id, &workspace(&*sandbox));
    let (status, body) = SandboxClient::new(sandbox.endpoint(), &grant)
        .raw("GET", "/v1/health", &[])
        .expect("request");
    assert_eq!(status, 401, "{}", String::from_utf8_lossy(&body));
}

#[test]
fn grant_that_does_not_cover_the_sandbox_workspace_is_refused() {
    let run = Run::new();
    let sandbox = run.provision();
    let grant = run.grant(&HOST_SIGNING_KEY, run.run_id, "/somewhere/else");
    let (status, body) = SandboxClient::new(sandbox.endpoint(), &grant)
        .raw("GET", "/v1/health", &[])
        .expect("request");
    assert_eq!(status, 403, "{}", String::from_utf8_lossy(&body));
}

#[test]
fn artifact_whose_body_does_not_match_its_digest_is_refused() {
    let run = Run::new();
    let sandbox = run.provision();
    let grant = run.grant(&HOST_SIGNING_KEY, run.run_id, &workspace(&*sandbox));
    let claimed = format!("/v1/artifacts/sha256:{}", "0".repeat(64));
    let (status, body) = SandboxClient::new(sandbox.endpoint(), &grant)
        .raw("PUT", &claimed, b"#!/bin/sh\necho hi\n")
        .expect("request");
    assert_eq!(status, 400, "{}", String::from_utf8_lossy(&body));
}

#[test]
fn command_past_its_timeout_is_killed_and_reported() {
    let run = Run::new();
    let sandbox = run.provision();
    let grant = run.grant(&HOST_SIGNING_KEY, run.run_id, &workspace(&*sandbox));
    let client = SandboxClient::new(sandbox.endpoint(), &grant);
    // A script, not a copied system binary: macOS launch constraints kill a
    // platform binary started from another path.
    let sleeper = client
        .upload_artifact(b"#!/bin/sh\nsleep 30\n")
        .expect("upload");
    let response = client
        .exec(&ExecRequest {
            artifact: sleeper,
            args: Vec::new(),
            timeout_ms: 300,
        })
        .expect("exec");
    assert!(response.timed_out, "{response:?}");
    assert_eq!(
        response.signal,
        Some(9),
        "killed with SIGKILL: {response:?}"
    );
    assert!(response.wall_ms < 5_000, "killed promptly: {response:?}");
}

#[test]
fn dropping_a_sandbox_stops_its_server_and_removes_its_root() {
    let run = Run::new();
    let sandbox = run.provision();
    let SandboxEndpoint::Socket(address) = sandbox.endpoint() else {
        panic!("the local provider serves on a loopback socket");
    };
    let root = sandbox
        .workspace_root()
        .parent()
        .expect("root")
        .to_path_buf();
    assert!(root.exists());
    drop(sandbox);
    assert!(!root.exists(), "sandbox root removed on drop");
    assert!(
        std::net::TcpStream::connect(address).is_err(),
        "exec server no longer accepts connections"
    );
}
