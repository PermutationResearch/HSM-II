use belief_audit::timestamp_now;
use serde_json::{json, Value};
use std::io::Write;
use std::process::{Command, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_belief-audit");

fn run(path: &std::path::Path, args: &[&str], input: Option<&Value>) -> Value {
    let mut child = Command::new(BIN)
        .arg("--db")
        .arg(path)
        .args(args)
        .current_dir(path.parent().unwrap())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    if let Some(input) = input {
        child
            .stdin
            .take()
            .unwrap()
            .write_all(&serde_json::to_vec(input).unwrap())
            .unwrap();
    }
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn native_cli_restores_and_replays_python_archive_outside_checkout() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("ledger.sqlite3");
    let fixture: Value = serde_json::from_str(include_str!("fixtures/python-v2.json")).unwrap();
    assert_eq!(
        run(
            &path,
            &["restore", "--file", "-"],
            Some(&fixture["archive"])
        )["restored"],
        4
    );
    for expected in fixture["audits"].as_array().unwrap() {
        let actual = run(
            &path,
            &[
                "read",
                "--company-id",
                "founder",
                "--workflow-id",
                "reconciliation",
                "--workflow-version",
                "v1",
                "--customer-id",
                "acme",
                "--as-of",
                expected["audit"]["as_of"].as_str().unwrap(),
            ],
            None,
        );
        assert_eq!(
            actual, *expected,
            "native CLI must replay existing v2 receipts without Python"
        );
    }
    assert_eq!(run(&path, &["export"], None), fixture["archive"]);
}

#[test]
fn native_help_has_no_filesystem_initialization() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("must-not-exist.sqlite3");
    let output = Command::new(BIN)
        .arg("--db")
        .arg(&path)
        .arg("--help")
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(!path.exists());
    assert!(String::from_utf8_lossy(&output.stdout).contains("embeddable"));
}

#[test]
fn native_import_preserves_receipts_across_processes_and_backup_is_exclusive() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("ledger.sqlite3");
    let mut body: Value = serde_json::from_str(include_str!("../examples/history.json")).unwrap();
    body["items"][0]["excerpt"] = json!("Exact source — Ω 🦀");
    let first = run(&path, &["import", "--file", "-"], Some(&body));
    assert_eq!(run(&path, &["import", "--file", "-"], Some(&body)), first);
    let result = run(
        &path,
        &[
            "read",
            "--company-id",
            "founder",
            "--workflow-id",
            "reconciliation",
            "--workflow-version",
            "v1",
            "--customer-id",
            "acme",
            "--as-of",
            &timestamp_now(),
        ],
        None,
    );
    assert_eq!(
        result["audit"]["receipts"][0]["item"]["excerpt"],
        body["items"][0]["excerpt"]
    );
    let backup = temp.path().join("existing.json");
    std::fs::write(&backup, b"preserve me").unwrap();
    let output = Command::new(BIN)
        .arg("--db")
        .arg(&path)
        .args(["export", "--file"])
        .arg(&backup)
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert_eq!(std::fs::read(backup).unwrap(), b"preserve me");
}

#[cfg(feature = "http")]
mod http {
    use super::*;
    use std::io::{BufRead, BufReader, Read};
    use std::net::TcpStream;
    use std::process::Child;
    use std::time::Duration;

    struct Server {
        child: Child,
        address: String,
        _directory: tempfile::TempDir,
    }
    impl Server {
        fn start() -> Self {
            let directory = tempfile::tempdir().unwrap();
            let db = directory.path().join("history.sqlite3");
            let token = directory.path().join("service.token");
            std::fs::write(&token, "test-only-service-bearer\n").unwrap();
            let child = Command::new(BIN)
                .arg("--db")
                .arg(db)
                .args(["serve", "--company-id", "founder", "--token-file"])
                .arg(token)
                .args(["--port", "0"])
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            let mut server = Self {
                child,
                address: String::new(),
                _directory: directory,
            };
            let mut line = String::new();
            BufReader::new(server.child.stdout.take().unwrap())
                .read_line(&mut line)
                .unwrap();
            let startup: Value =
                serde_json::from_str(&line).expect("server must announce its listening address");
            server.address = startup["listening"]
                .as_str()
                .unwrap()
                .trim_start_matches("http://")
                .to_owned();
            assert!(!line.contains("test-only-service-bearer"));
            server
        }
        fn request(
            &self,
            method: &str,
            path: &str,
            token: Option<&str>,
            body: Option<&Value>,
        ) -> (u16, Value) {
            let mut stream = TcpStream::connect(&self.address).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let content = body
                .map(|v| serde_json::to_vec(v).unwrap())
                .unwrap_or_default();
            let auth = token
                .map(|t| format!("Authorization: Bearer {t}\r\n"))
                .unwrap_or_default();
            write!(stream,"{method} {path} HTTP/1.1\r\nHost: localhost\r\n{auth}Content-Length: {}\r\nConnection: close\r\n\r\n",content.len()).unwrap();
            stream.write_all(&content).unwrap();
            let mut response = String::new();
            stream.read_to_string(&mut response).unwrap();
            let (headers, json) = response
                .split_once("\r\n\r\n")
                .expect("framed HTTP response");
            let status = headers.split_whitespace().nth(1).unwrap().parse().unwrap();
            (status, serde_json::from_str(json).unwrap())
        }
    }
    impl Drop for Server {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    #[test]
    fn real_native_http_import_read_and_company_bound_credentials() {
        let server = Server::start();
        let root = "/api/company/companies/founder/belief-audit";
        let (status, _) = server.request("GET", root, None, None);
        assert_eq!(status, 401);
        let mut body: Value =
            serde_json::from_str(include_str!("../examples/history.json")).unwrap();
        body.as_object_mut().unwrap().remove("company_id");
        let (status, imported) = server.request(
            "POST",
            &format!("{root}/import"),
            Some("test-only-service-bearer"),
            Some(&body),
        );
        assert_eq!(status, 200);
        let query = format!(
            "{root}?workflow_id=reconciliation&workflow_version=v1&customer_id=acme&as_of={}",
            timestamp_now()
        );
        let (status, read) = server.request("GET", &query, Some("test-only-service-bearer"), None);
        assert_eq!(status, 200);
        assert_eq!(read["audit"]["receipts"], imported["receipts"]);
        let (status, _) = server.request(
            "GET",
            &query.replace("companies/founder/", "companies/foreign/"),
            Some("test-only-service-bearer"),
            None,
        );
        assert_eq!(status, 403);
        let (status, _) = server.request("GET", &query, Some("wrong-credential"), None);
        assert_eq!(status, 401);
        body["items"][0]["kind"] = json!("paid_pilot_accepted");
        let (status, _) = server.request(
            "POST",
            &format!("{root}/import"),
            Some("test-only-service-bearer"),
            Some(&body),
        );
        assert_eq!(
            status, 400,
            "history callers cannot mint commercial authority"
        );
    }
}
