#![cfg(feature = "ingest")]

#[cfg(feature = "integrations")]
use serde_json::json;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_belief-audit");
const SCOPE: [&str; 8] = [
    "--company-id",
    "founder",
    "--workflow-id",
    "reconciliation",
    "--workflow-version",
    "v1",
    "--customer-id",
    "acme",
];

fn run(db: &Path, args: &[&str]) -> Output {
    Command::new(BIN)
        .arg("--db")
        .arg(db)
        .args(args)
        .current_dir(db.parent().unwrap())
        .output()
        .unwrap()
}
fn success(output: Output) -> Value {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}
fn notes(directory: &Path) -> PathBuf {
    let path = directory.join("notes.txt");
    std::fs::write(
        &path,
        "We keep finding errors every week. This is urgent. We have no budget.",
    )
    .unwrap();
    path
}

#[test]
fn native_raw_history_ingestion_is_automatic_grounded_and_replayable() {
    let directory = tempfile::tempdir().unwrap();
    let db = directory.path().join("history.sqlite3");
    let path = notes(directory.path());
    let mut arguments = vec![
        "ingest",
        "--file",
        path.to_str().unwrap(),
        "--occurred-at",
        "2026-11-01T00:00:00Z",
    ];
    arguments.extend(SCOPE);
    let first = success(run(&db, &arguments));
    let repeated = success(run(&db, &arguments));
    assert_eq!(first, repeated);
    assert_eq!(first["sources"].as_array().unwrap().len(), 1);
    assert!(
        !first["evidence"].as_array().unwrap().is_empty(),
        "plain source statements should produce candidate beliefs"
    );
    for record in first["evidence"].as_array().unwrap() {
        assert!(
            matches!(
                record["item"]["signal"].as_str(),
                Some("statement" | "compliment")
            ),
            "extracted prose must not become verified commercial authority"
        );
        assert!(first["sources"][0]["document"]["text"]
            .as_str()
            .unwrap()
            .contains(record["item"]["excerpt"].as_str().unwrap()));
    }
    let mut arguments = vec!["sources"];
    arguments.extend(SCOPE);
    assert_eq!(success(run(&db, &arguments)), first["sources"]);
}

#[test]
fn native_archive_restores_original_raw_sources_and_evidence() {
    let directory = tempfile::tempdir().unwrap();
    let db = directory.path().join("original.sqlite3");
    let path = notes(directory.path());
    let mut arguments = vec![
        "ingest",
        "--file",
        path.to_str().unwrap(),
        "--occurred-at",
        "2026-11-01T00:00:00Z",
    ];
    arguments.extend(SCOPE);
    success(run(&db, &arguments));
    let archive = directory.path().join("archive.json");
    let output = run(&db, &["archive", "--file", archive.to_str().unwrap()]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let archived: Value = serde_json::from_slice(&std::fs::read(&archive).unwrap()).unwrap();
    assert_eq!(archived["format"], "belief-audit.archive.v1");
    assert!(!archived["sources"].as_array().unwrap().is_empty());
    let recovered = directory.path().join("recovered.sqlite3");
    let restored = success(run(
        &recovered,
        &["restore-archive", "--file", archive.to_str().unwrap()],
    ));
    assert!(restored["restored"].as_u64().unwrap() > 0);
    assert_eq!(success(run(&recovered, &["archive"])), archived);
    assert_eq!(
        success(run(
            &recovered,
            &["restore-archive", "--file", archive.to_str().unwrap()]
        ))["restored"],
        0
    );
}

#[test]
fn undated_raw_files_are_refused_without_inventing_business_timestamps() {
    let directory = tempfile::tempdir().unwrap();
    let db = directory.path().join("history.sqlite3");
    let path = notes(directory.path());
    let mut args = vec!["ingest", "--file", path.to_str().unwrap()];
    args.extend(SCOPE);
    let output = run(&db, &args);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("occurred-at"));
}

#[cfg(feature = "integrations")]
#[test]
fn transcription_validates_scope_and_credentials_before_contacting_a_provider() {
    let directory = tempfile::tempdir().unwrap();
    let db = directory.path().join("history.sqlite3");
    let path = directory.path().join("call.wav");
    std::fs::write(&path, b"synthetic fixture").unwrap();
    let output = run(
        &db,
        &[
            "transcribe",
            "--file",
            path.to_str().unwrap(),
            "--endpoint",
            "http://127.0.0.1:1/v1/audio/transcriptions",
            "--model",
            "fixture-model",
            "--company-id",
            "founder",
        ],
    );
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("all four scope fields"));
    let mut args = vec![
        "transcribe",
        "--file",
        path.to_str().unwrap(),
        "--endpoint",
        "http://127.0.0.1:1/v1/audio/transcriptions",
        "--model",
        "fixture-model",
    ];
    args.extend(SCOPE);
    let output = run(&db, &args);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("occurred-at"));
    assert!(
        !db.exists(),
        "invalid command must not initialize or write a history log"
    );
}

#[cfg(feature = "integrations")]
#[test]
fn account_listing_and_disconnect_use_only_references_and_preserve_history() {
    let directory = tempfile::tempdir().unwrap();
    let db = directory.path().join("history.sqlite3");
    let path = notes(directory.path());
    let mut args = vec![
        "ingest",
        "--file",
        path.to_str().unwrap(),
        "--occurred-at",
        "2026-11-01T00:00:00Z",
    ];
    args.extend(SCOPE);
    success(run(&db, &args));
    let before = success(run(&db, &["archive"]));
    let accounts = directory.path().join("accounts.json");
    let profile = json!({"name":"stripe-test","provider":"stripe","scope":{"company_id":"founder","workflow_id":"reconciliation","workflow_version":"v1","customer_id":"acme"},"remote_customer":"cus_fixture","credential":{"kind":"environment","name":"BELIEF_FIXTURE_TOKEN"},"base_url":null,"verified_identity":"acct_fixture"});
    std::fs::write(
        &accounts,
        serde_json::to_vec(&json!([profile.clone()])).unwrap(),
    )
    .unwrap();
    let listed = success(run(
        &db,
        &["account-list", "--accounts", accounts.to_str().unwrap()],
    ));
    assert_eq!(listed["accounts"], json!([profile]));
    assert_eq!(
        success(run(
            &db,
            &[
                "account-disconnect",
                "--accounts",
                accounts.to_str().unwrap(),
                "--name",
                "stripe-test"
            ]
        ))["disconnected"],
        true
    );
    assert_eq!(success(run(&db, &["archive"])), before);
}
