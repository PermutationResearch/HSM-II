use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

static FIXTURE_ID: AtomicU64 = AtomicU64::new(0);

fn binary() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_cargo-anti-rust-slop"))
}

fn fixture(name: &str) -> PathBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let source = root.join("tests/fixtures").join(name);
    let destination = root.join("target/fixture-tests/sources").join(format!(
        "{name}-{}-{}",
        std::process::id(),
        FIXTURE_ID.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(destination.join("src")).expect("create materialized fixture");
    fs::copy(
        source.join("Cargo.toml.fixture"),
        destination.join("Cargo.toml"),
    )
    .expect("copy fixture manifest");
    fs::copy(source.join("src/lib.rs"), destination.join("src/lib.rs"))
        .expect("copy fixture source");
    destination.join("Cargo.toml")
}

fn run(arguments: &[&str]) -> Output {
    Command::new(binary())
        .args(arguments)
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .env(
            "CARGO_TARGET_DIR",
            Path::new(env!("CARGO_MANIFEST_DIR")).join("target/fixture-tests/builds"),
        )
        .output()
        .expect("run cargo-anti-rust-slop")
}

#[test]
fn help_and_rule_catalog_are_available() {
    let help = run(&["--help"]);
    assert!(help.status.success());
    assert!(String::from_utf8_lossy(&help.stdout).contains("evidence-backed Rust quality gates"));

    let rules = run(&["list-rules", "--format", "json"]);
    assert!(rules.status.success());
    let value: Value = serde_json::from_slice(&rules.stdout).expect("valid JSON rule catalog");
    assert_eq!(value.as_array().map(Vec::len), Some(8));
}

#[test]
fn dry_run_json_keeps_not_run_distinct_from_passed() {
    let manifest = fixture("clean");
    let output = run(&[
        "check",
        "--manifest-path",
        manifest.to_str().expect("UTF-8 fixture path"),
        "--profile",
        "fast",
        "--format",
        "json",
        "--dry-run",
        "--no-locked",
    ]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let value: Value = serde_json::from_slice(&output.stdout).expect("valid JSON report");
    assert_eq!(value["summary"]["passed"], 0);
    assert_eq!(value["summary"]["not_run"], 2);
    assert_eq!(value["gate_passed"], false);
    assert_eq!(value["checks"][0]["status"], "not_run");
}

#[test]
fn fast_profile_passes_on_clean_fixture() {
    let manifest = fixture("clean");
    let relative_manifest = manifest
        .strip_prefix(env!("CARGO_MANIFEST_DIR"))
        .expect("fixture below package root");
    let output = run(&[
        "check",
        "--manifest-path",
        relative_manifest.to_str().expect("UTF-8 fixture path"),
        "--profile",
        "fast",
        "--no-locked",
    ]);

    assert!(
        output.status.success(),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("[PASS] format"));
    assert!(stdout.contains("[PASS] check"));
}

#[test]
fn strict_clippy_failure_produces_nonzero_truthful_evidence() {
    let manifest = fixture("failing");
    let output = run(&[
        "check",
        "--manifest-path",
        manifest.to_str().expect("UTF-8 fixture path"),
        "--profile",
        "ci",
        "--format",
        "json",
        "--fail-fast",
        "--no-locked",
    ]);

    assert!(!output.status.success());
    let value: Value = serde_json::from_slice(&output.stdout).expect("valid JSON failure report");
    assert_eq!(value["gate_passed"], false);
    let checks = value["checks"].as_array().expect("checks array");
    let strict = checks
        .iter()
        .find(|check| check["id"] == "clippy-strict")
        .expect("strict Clippy result");
    assert_eq!(strict["status"], "failed");
    assert_ne!(strict["exit_code"], 0);
    assert!(checks.iter().any(|check| check["status"] == "skipped"));
}
