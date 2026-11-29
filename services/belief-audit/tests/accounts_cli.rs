#![cfg(feature = "integrations")]

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use belief_audit::timestamp_now;
use serde_json::{json, Value};

const BIN: &str = env!("CARGO_BIN_EXE_belief-audit");
const TOKEN: &str = "fixture-cli-account-secret";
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

/// Owns the provider fixture and joins it even when a test assertion unwinds.
struct StripeFixture {
    address: String,
    stop: Arc<AtomicBool>,
    requests: Arc<Mutex<Vec<String>>>,
    worker: Option<JoinHandle<()>>,
}

impl StripeFixture {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let captured = requests.clone();
        let worker = thread::spawn(move || serve_fixture(listener, stopped, captured));
        Self {
            address,
            stop,
            requests,
            worker: Some(worker),
        }
    }
}

impl Drop for StripeFixture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(&self.address);
        if let Some(worker) = self.worker.take() {
            worker.join().expect("Stripe fixture worker must complete");
        }
    }
}

fn serve_fixture(
    listener: TcpListener,
    stopped: Arc<AtomicBool>,
    captured: Arc<Mutex<Vec<String>>>,
) {
    while let Ok((mut stream, _)) = listener.accept() {
        if stopped.load(Ordering::SeqCst) {
            break;
        }
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let request = read_headers(&stream);
        let target = request.split_whitespace().nth(1).unwrap_or("");
        let (status, body) = provider_response(target, &request);
        captured.lock().unwrap().push(target.to_owned());
        let body = serde_json::to_vec(&body).unwrap();
        write!(stream, "HTTP/1.1 {status} Fixture\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).unwrap();
        stream.write_all(&body).unwrap();
    }
}

fn read_headers(stream: &TcpStream) -> String {
    let mut reader = BufReader::new(stream);
    let mut request = String::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
            break;
        }
        request.push_str(&line);
    }
    request
}

fn provider_response(target: &str, request: &str) -> (u16, Value) {
    let authorized = request.lines().any(|line| {
        line.split_once(':').is_some_and(|(name, value)| {
            name.eq_ignore_ascii_case("authorization") && value.trim() == format!("Bearer {TOKEN}")
        })
    });
    if !authorized {
        return (401, json!({"error":"fixture authorization required"}));
    }
    if target == "/v1/account" {
        return (200, json!({"id":"acct_verified"}));
    }
    if target != "/v1/invoices?customer=cus_target&status=paid&limit=100" {
        return (400, json!({"error":"customer-scoped invoices required"}));
    }
    (
        200,
        json!({"data":[{
        "id":"in_live", "customer":"cus_target", "status":"paid", "amount_paid":2400,
        "currency":"usd", "livemode":true, "paid_out_of_band":false,
        "status_transitions":{"paid_at":1793534400},
        "description":"Customer paid for reconciliation."
    }], "has_more":false}),
    )
}

fn run(database: &Path, args: &[&str]) -> Value {
    let output = Command::new(BIN)
        .arg("--db")
        .arg(database)
        .args(args)
        .current_dir(database.parent().unwrap())
        .stdin(Stdio::null())
        .output()
        .unwrap();
    for bytes in [&output.stdout, &output.stderr] {
        assert!(
            !String::from_utf8_lossy(bytes).contains(TOKEN),
            "CLI output must not disclose the resolved credential"
        );
    }
    assert!(
        output.status.success(),
        "CLI failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn scoped(database: &Path, command: &str, extra: &[&str]) -> Value {
    let mut args = vec![command];
    args.extend(SCOPE);
    args.extend_from_slice(extra);
    run(database, &args)
}

#[test]
fn native_account_sync_retains_payment_receipts_and_replays_idempotently() {
    let fixture = StripeFixture::start();
    let directory = tempfile::tempdir().unwrap();
    let database = directory.path().join("ledger.sqlite3");
    let accounts = directory.path().join("accounts.json");
    let credentials = directory.path().join("stripe-token");
    let profile = directory.path().join("stripe-profile.json");
    std::fs::write(&credentials, format!("{TOKEN}\n")).unwrap();
    std::fs::write(&profile, serde_json::to_vec(&json!({
        "name":"sales", "provider":"stripe", "remote_customer":"cus_target",
        "scope":{"company_id":"founder","workflow_id":"reconciliation","workflow_version":"v1","customer_id":"acme"},
        "credential":{"kind":"file","path":credentials},
        "base_url":format!("http://{}",fixture.address)
    })).unwrap()).unwrap();
    let accounts_path = accounts.to_str().unwrap();
    let connected = run(
        &database,
        &[
            "account-add",
            "--file",
            profile.to_str().unwrap(),
            "--accounts",
            accounts_path,
        ],
    );
    assert_eq!(connected["account"]["verified_identity"], "acct_verified");
    assert!(
        !std::fs::read_to_string(&accounts).unwrap().contains(TOKEN),
        "connected account profiles must retain references rather than secrets"
    );
    let sync_args = [
        "account-sync",
        "--name",
        "sales",
        "--accounts",
        accounts_path,
    ];
    let first = run(&database, &sync_args);
    let sources = scoped(&database, "sources", &[]);
    let archive = run(&database, &["archive"]);
    assert_eq!(sources.as_array().unwrap().len(), 1);
    assert_eq!(
        sources[0]["document"]["text"],
        "Stripe invoice in_live: status=paid, amount_paid=2400 usd, live=true, paid_out_of_band=false. Customer paid for reconciliation."
    );
    assert_eq!(first["commercial_receipts"].as_array().unwrap().len(), 1);
    assert_eq!(first["ingest"]["sources"][0]["id"], sources[0]["id"]);

    let audit = scoped(&database, "read", &["--as-of", &timestamp_now()]);
    assert_eq!(audit["audit"]["willingness_to_pay"]["status"], "confirmed");
    let belief = audit["audit"]["beliefs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|belief| belief["dimension"] == "willingness_to_pay")
        .unwrap();
    assert_eq!(belief["state"], "Known");
    assert_eq!(
        belief["claims"][0]["supporting_receipt_ids"][0],
        first["commercial_receipts"][0]["id"]
    );

    assert_eq!(
        run(&database, &sync_args),
        first,
        "unchanged provider history must reuse original receipts"
    );
    assert_eq!(scoped(&database, "sources", &[]), sources);
    assert_eq!(run(&database, &["archive"]), archive);
    let listed = run(&database, &["account-list", "--accounts", accounts_path]);
    assert_eq!(listed["accounts"].as_array().unwrap().len(), 1);
    assert_eq!(
        run(
            &database,
            &[
                "account-disconnect",
                "--name",
                "sales",
                "--accounts",
                accounts_path
            ]
        )["disconnected"],
        true
    );
    assert_eq!(
        run(&database, &["archive"]),
        archive,
        "disconnect must preserve historical evidence"
    );
    assert_eq!(
        std::fs::read_to_string(&credentials).unwrap(),
        format!("{TOKEN}\n")
    );
    for retained in [&database, &accounts] {
        assert!(
            !std::fs::read(retained)
                .unwrap()
                .windows(TOKEN.len())
                .any(|window| window == TOKEN.as_bytes()),
            "credential must not be retained in ledger or account profiles"
        );
    }
    assert_eq!(
        *fixture.requests.lock().unwrap(),
        [
            "/v1/account",
            "/v1/invoices?customer=cus_target&status=paid&limit=100",
            "/v1/invoices?customer=cus_target&status=paid&limit=100",
        ]
    );
}
