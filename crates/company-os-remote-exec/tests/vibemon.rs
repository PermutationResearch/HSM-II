//! A real microVM per test: what a guest can reach, who may call it, and that
//! nothing survives its owner. `scripts/vibemon-sandbox-check.sh` builds the
//! guest server and sets the paths these tests need.

#![cfg(unix)]

mod common;

use base64::{engine::general_purpose::STANDARD, Engine as _};
use common::{Run, HOST_SIGNING_KEY, OTHER_SIGNING_KEY};
use company_os_remote_exec::{
    ExecRequest, RateCard, Sandbox, SandboxClient, SandboxEndpoint, SandboxProvider,
    SharedCheckout, VibemonProvider,
};
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

fn from_env(name: &str) -> PathBuf {
    std::env::var_os(name)
        .unwrap_or_else(|| panic!("{name} is not set; run scripts/vibemon-sandbox-check.sh"))
        .into()
}

fn provider() -> VibemonProvider {
    VibemonProvider {
        vmon: from_env("HSM_VMON_BIN"),
        kernel: from_env("HSM_VMON_KERNEL"),
        guest_server: from_env("HSM_GUEST_EXECD"),
        checkout: None,
        rate_card: RateCard::E2B_2026_09,
    }
}

fn boot(run: &Run) -> (Box<dyn Sandbox>, SandboxClient) {
    boot_with(&provider(), run)
}

fn boot_with(provider: &VibemonProvider, run: &Run) -> (Box<dyn Sandbox>, SandboxClient) {
    let sandbox = provider.provision(&run.spec()).expect("microVM boots");
    let workspace = sandbox.workspace_root().display().to_string();
    let grant = run.grant(&HOST_SIGNING_KEY, run.run_id, &workspace);
    let client = SandboxClient::new(sandbox.endpoint(), &grant);
    (sandbox, client)
}

fn upload_probe(client: &SandboxClient) -> String {
    let directory = tempfile::tempdir().expect("probe directory");
    let probe = directory.path().join("probe");
    let status = Command::new("rustc")
        .args(["--edition", "2021", "-O", "--target"])
        .arg(format!("{}-unknown-linux-musl", std::env::consts::ARCH))
        .args(["-C", "linker=rust-lld", "-o"])
        .arg(&probe)
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/vm-probe/main.rs"
        ))
        .status()
        .expect("run rustc");
    assert!(status.success(), "probe builds for the guest");
    client
        .upload_artifact(&std::fs::read(&probe).expect("read probe"))
        .expect("upload probe")
}

/// Processes whose command line names this run.
fn vm_processes(run: &Run) -> usize {
    let output = Command::new("pgrep")
        .args(["-f", &run.run_id.to_string()])
        .output()
        .expect("run pgrep");
    String::from_utf8_lossy(&output.stdout).lines().count()
}

#[test]
#[ignore = "boots a microVM; run scripts/vibemon-sandbox-check.sh"]
fn a_command_sees_only_the_guest_and_cannot_write_its_memory() {
    let run = Run::new();
    let (_sandbox, client) = boot(&run);
    let health = client.health().expect("health");
    assert_eq!(
        health.memory_projection_digest,
        run.memory.digest().expect("digest"),
        "the guest booted with the host's projection"
    );
    let response = client
        .exec(&ExecRequest {
            artifact: upload_probe(&client),
            // This source tree exists on the host, so a guest that could read
            // the host would find it.
            args: vec![env!("CARGO_MANIFEST_DIR").into()],
            timeout_ms: 10_000,
        })
        .expect("exec");
    let stdout = STANDARD.decode(&response.stdout_b64).expect("stdout");
    let stderr = STANDARD.decode(&response.stderr_b64).expect("stderr");
    assert_eq!(
        String::from_utf8_lossy(&stdout).lines().collect::<Vec<_>>(),
        [
            "uid=1000",
            "root=dev,init,proc,root,sandbox,sys",
            "network_cards=0",
            "network_connect=false",
            "host_path=false",
            "workspace_write=true",
            "memory_read=true",
            "memory_write=false",
            "server_write=false",
        ],
        "stderr: {}",
        String::from_utf8_lossy(&stderr)
    );
    assert_eq!(response.exit_status, Some(7), "exit status is carried back");

    let proposals = client.proposals().expect("proposals");
    let accepted: Vec<&str> = proposals
        .proposals
        .iter()
        .map(|collected| collected.proposal.content.as_str())
        .collect();
    assert_eq!(accepted, ["from the guest"]);
    let rejected: Vec<&str> = proposals
        .rejected
        .iter()
        .map(|rejected| rejected.file.as_str())
        .collect();
    assert_eq!(rejected, ["002-pipe.json"], "a pipe cannot hang the server");
}

#[test]
#[ignore = "boots a microVM; run scripts/vibemon-sandbox-check.sh"]
fn a_guest_refuses_bad_requests_and_kills_a_command_at_its_timeout() {
    let run = Run::new();
    let (sandbox, client) = boot(&run);
    let workspace = sandbox.workspace_root().display().to_string();
    for (grant, expected) in [
        (run.grant(&OTHER_SIGNING_KEY, run.run_id, &workspace), 401),
        (
            run.grant(&HOST_SIGNING_KEY, uuid::Uuid::new_v4(), &workspace),
            403,
        ),
        (run.grant(&HOST_SIGNING_KEY, run.run_id, "/elsewhere"), 403),
    ] {
        let (status, body) = SandboxClient::new(sandbox.endpoint(), &grant)
            .raw("GET", "/v1/health", &[])
            .expect("request");
        assert_eq!(status, expected, "{}", String::from_utf8_lossy(&body));
    }
    let claimed = format!("/v1/artifacts/sha256:{}", "0".repeat(64));
    let (status, body) = client.raw("PUT", &claimed, b"other").expect("request");
    assert_eq!(status, 400, "{}", String::from_utf8_lossy(&body));

    let response = client
        .exec(&ExecRequest {
            artifact: upload_probe(&client),
            args: vec!["sleep".into()],
            timeout_ms: 300,
        })
        .expect("exec");
    assert!(response.timed_out, "{response:?}");
    assert_eq!(response.signal, Some(9), "{response:?}");
}

#[test]
#[ignore = "boots a microVM; run scripts/vibemon-sandbox-check.sh"]
fn destroying_or_dropping_a_sandbox_leaves_no_vm() {
    for explicitly in [true, false] {
        let run = Run::new();
        let (sandbox, _client) = boot(&run);
        #[allow(
            irrefutable_let_patterns,
            reason = "only host builds have the other kind"
        )]
        let SandboxEndpoint::Socket(address) = sandbox.endpoint() else {
            panic!("a local microVM answers on a loopback socket");
        };
        assert_eq!(vm_processes(&run), 1, "the VM is running");
        if explicitly {
            let lifetime = sandbox.destroy().expect("destroy");
            assert!(lifetime > Duration::ZERO);
        } else {
            drop(sandbox);
        }
        assert_eq!(vm_processes(&run), 0, "explicitly={explicitly}");
        assert!(
            std::net::TcpStream::connect(address).is_err(),
            "nothing listens for a destroyed sandbox"
        );
    }
}

fn ovnfs(args: &[&str]) -> serde_json::Value {
    let output = Command::new("ovnfs")
        .args(args)
        .arg("--json")
        .output()
        .expect("run ovnfs");
    assert!(
        output.status.success(),
        "ovnfs {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap_or_default()
}

/// Removes the checkout even when an assertion fails.
struct Checkout(String);

impl Drop for Checkout {
    fn drop(&mut self) {
        let _ = Command::new("ovnfs").args(["rm", &self.0]).status();
    }
}

#[test]
#[ignore = "boots a microVM; run scripts/vibemon-sandbox-check.sh"]
fn a_shared_checkout_is_the_workspace_and_its_source_never_changes() {
    let source = tempfile::tempdir().expect("source folder");
    std::fs::write(source.path().join("hello.txt"), "from the host").expect("source file");
    let checkout = Checkout(format!("vm-test-{}", uuid::Uuid::new_v4().simple()));
    ovnfs(&[
        "new",
        &source.path().display().to_string(),
        "--name",
        &checkout.0,
    ]);

    for writable in [false, true] {
        let mut share = vec!["share", checkout.0.as_str()];
        if writable {
            share.push("--rw");
        }
        let socket = ovnfs(&share)["socket"]
            .as_str()
            .expect("share socket")
            .into();
        let provider = VibemonProvider {
            checkout: Some(SharedCheckout { socket, writable }),
            ..provider()
        };
        let run = Run::new();
        let (_sandbox, client) = boot_with(&provider, &run);
        let response = client
            .exec(&ExecRequest {
                artifact: upload_probe(&client),
                args: vec!["/sandbox/workspace/hello.txt".into()],
                timeout_ms: 10_000,
            })
            .expect("exec");
        let stdout = STANDARD.decode(&response.stdout_b64).expect("stdout");
        let stdout = String::from_utf8_lossy(&stdout);
        assert!(
            stdout.contains("host_path=true"),
            "checkout is mounted: {stdout}"
        );
        assert!(
            stdout.contains(&format!("workspace_write={writable}")),
            "writable={writable}: {stdout}"
        );
    }
    let changes = ovnfs(&["diff", &checkout.0]).to_string();
    assert!(
        changes.contains("note.txt"),
        "the guest's write is in the checkout: {changes}"
    );
    assert!(
        !source.path().join("note.txt").exists(),
        "the source folder is untouched"
    );
}
