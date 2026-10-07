//! End to end through the typed command lane: the unchanged `CommandRunner`
//! admits and receipts a command whose program is built on the host and run
//! in a sandbox by `RemoteExecutor`.
//!
//! Kept as the only test in this binary because it points `CARGO_TARGET_DIR`
//! at a private directory for the fixture build.

#![cfg(unix)]

mod common;

use common::{Run, HOST_SIGNING_KEY, SHAPE};
use company_os_command_runner::{
    CommandContext, CommandRunner, CommandStatus, MemoryLedger, ProcessExecutor, ResolvedCommand,
    COMMAND_RECEIPT_SCHEMA,
};
use company_os_core::command_registry::{
    ApprovalClass, Authority, ExecutionOperation, IdempotencyMode, IdempotencyPolicy, RetryPolicy,
    RetryStrategy, SideEffect, StdioMode, TimeoutPolicy,
};
use company_os_remote_exec::{RateCard, RemoteExecutor};
use std::fs;
use std::path::Path;

fn copy_fixture(destination: &Path) {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/memory-reader");
    fs::create_dir_all(destination.join("src")).expect("fixture dirs");
    fs::copy(source.join("Cargo.toml"), destination.join("Cargo.toml")).expect("copy manifest");
    fs::copy(source.join("src/main.rs"), destination.join("src/main.rs")).expect("copy main");
}

fn operation() -> ExecutionOperation {
    ExecutionOperation {
        id: "company_os.test.memory_reader".into(),
        version: "1.0.0".into(),
        argv: vec!["--typed".into()],
        inputs: vec!["arguments".into()],
        outputs: vec!["stdout".into()],
        side_effects: vec![SideEffect::None],
        authority: Authority::ReadOnly,
        approval_class: ApprovalClass::None,
        timeout: TimeoutPolicy::Fixed { seconds: 120 },
        retry_policy: RetryPolicy {
            strategy: RetryStrategy::None,
            max_attempts: 1,
        },
        idempotency: IdempotencyPolicy {
            mode: IdempotencyMode::Inherent,
            key_source: None,
        },
        receipt_schema: COMMAND_RECEIPT_SCHEMA.into(),
        stdio: StdioMode::Captured,
    }
}

#[test]
fn typed_command_runs_in_the_sandbox_and_returns_receipt_cost_and_proposals() {
    let repository = tempfile::tempdir().expect("fixture repository");
    copy_fixture(repository.path());
    let build_target = tempfile::tempdir().expect("fixture target dir");
    // Single test in this binary: no other thread reads the environment.
    std::env::set_var("CARGO_TARGET_DIR", build_target.path());

    let run = Run::new();
    let sandbox = run.provision();
    let sandbox_root = sandbox
        .workspace_root()
        .parent()
        .expect("sandbox root")
        .to_path_buf();
    let grant = run.grant(
        &HOST_SIGNING_KEY,
        run.run_id,
        &sandbox.workspace_root().display().to_string(),
    );
    let executor = RemoteExecutor::connect(
        ProcessExecutor::new(repository.path()),
        sandbox,
        &grant,
        &run.memory.digest().expect("projection digest"),
    )
    .expect("executor should bind to the sandbox");

    let ledger = MemoryLedger::default();
    let result = CommandRunner::new(&executor, ledger)
        .run_resolved(
            ResolvedCommand {
                legacy_path: "scripts/test-memory-reader".into(),
                typed_target: "src/main.rs".into(),
                operation: operation(),
            },
            vec!["hello".into()],
            CommandContext::for_cli(),
        )
        .expect("runner should produce a result");

    let stdout = String::from_utf8_lossy(&result.output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&result.output.stderr).into_owned();
    assert_eq!(
        result.receipt.status,
        CommandStatus::Succeeded,
        "receipt error: {:?}; stderr: {stderr}",
        result.receipt.error
    );
    assert!(
        stdout.contains("args=--typed,hello"),
        "argv reached the sandbox: {stdout}"
    );
    assert!(
        stdout.contains("sees_entry=true"),
        "memory projection visible: {stdout}"
    );
    assert!(
        stdout.contains("memory_create=denied"),
        "memory dir read-only: {stdout}"
    );
    assert!(
        stdout.contains("projection_overwrite=denied"),
        "projection read-only: {stdout}"
    );
    let cost = result
        .receipt
        .cost
        .as_ref()
        .expect("receipt carries a cost");
    assert_eq!(cost.unit, "usd");
    assert!(
        cost.amount_microunits > 0,
        "a run that took time costs something"
    );

    let report = executor.finish().expect("sandbox teardown");
    let accepted: Vec<&str> = report
        .proposals
        .proposals
        .iter()
        .map(|collected| collected.proposal.content.as_str())
        .collect();
    assert_eq!(accepted, vec!["Vendor X invoices arrive on the 3rd"]);
    let rejected: Vec<&str> = report
        .proposals
        .rejected
        .iter()
        .map(|rejected| rejected.file.as_str())
        .collect();
    assert_eq!(rejected, vec!["002-malformed.json", "003-symlink.json"]);
    assert_eq!(report.exec.exec_count, 1);
    assert_eq!(report.rate_card, RateCard::E2B_2026_09.name);
    assert_eq!(
        report.estimated_cost_micro_usd,
        RateCard::E2B_2026_09.estimate_micro_usd(SHAPE, report.lifetime)
    );
    assert!(!sandbox_root.exists(), "teardown removes the sandbox root");
}
