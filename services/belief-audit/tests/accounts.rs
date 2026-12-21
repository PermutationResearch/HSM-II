#![cfg(feature = "integrations")]

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use belief_audit::integrations::accounts::{Account, AccountStore, CredentialRef, Provider};
use belief_audit::integrations::oauth::{GoogleOAuthClient, OAuthPending};
use belief_audit::integrations::transport::CurlTransport;
use belief_audit::Scope;
use serde_json::{json, Value};

#[derive(Clone)]
struct Captured {
    target: String,
    headers: String,
    body: String,
}
struct Server {
    address: String,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
    requests: Arc<Mutex<Vec<Captured>>>,
}
impl Server {
    fn start(handler: impl Fn(&Captured) -> (u16, Value) + Send + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let captured = requests.clone();
        let worker = thread::spawn(move || serve_fixture(listener, stopped, captured, handler));
        Self {
            address,
            stop,
            worker: Some(worker),
            requests,
        }
    }
    fn url(&self) -> String {
        format!("http://{}", self.address)
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(&self.address);
        if let Some(worker) = self.worker.take() {
            worker.join().expect("fixture server must join cleanly");
        }
    }
}
fn serve_fixture(
    listener: TcpListener,
    stopped: Arc<AtomicBool>,
    captured: Arc<Mutex<Vec<Captured>>>,
    handler: impl Fn(&Captured) -> (u16, Value),
) {
    while let Ok((mut stream, _)) = listener.accept() {
        if stopped.load(Ordering::SeqCst) {
            break;
        }
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let request = read_request(&mut stream);
        let (status, value) = handler(&request);
        captured.lock().unwrap().push(request);
        let body = serde_json::to_vec(&value).unwrap();
        let _=write!(stream,"HTTP/1.1 {status} Test\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",body.len());
        let _ = stream.write_all(&body);
    }
}

fn read_request(stream: &mut TcpStream) -> Captured {
    let mut bytes = Vec::new();
    let header_end;
    loop {
        let mut buffer = [0; 4096];
        let count = stream.read(&mut buffer).unwrap();
        assert_ne!(count, 0);
        bytes.extend_from_slice(&buffer[..count]);
        if let Some(index) = bytes.windows(4).position(|v| v == b"\r\n\r\n") {
            header_end = index + 4;
            break;
        }
    }
    let headers = String::from_utf8(bytes[..header_end].to_vec()).unwrap();
    let length = headers
        .lines()
        .find_map(|line| {
            line.split_once(':')
                .filter(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                .and_then(|(_, v)| v.trim().parse::<usize>().ok())
        })
        .unwrap_or(0);
    while bytes.len() - header_end < length {
        let mut buffer = [0; 4096];
        let count = stream.read(&mut buffer).unwrap();
        assert_ne!(count, 0);
        bytes.extend_from_slice(&buffer[..count]);
    }
    Captured {
        target: headers.split_whitespace().nth(1).unwrap().to_owned(),
        headers,
        body: String::from_utf8(bytes[header_end..header_end + length].to_vec()).unwrap(),
    }
}
fn scope() -> Scope {
    Scope {
        company_id: "founder".into(),
        workflow_id: "reconciliation".into(),
        workflow_version: "v1".into(),
        customer_id: "customer-one".into(),
    }
}
fn profile(provider: Provider, base_url: String, credential: CredentialRef) -> Account {
    Account {
        name: "sales".into(),
        provider,
        scope: scope(),
        remote_customer: match provider {
            Provider::Stripe => "cus_target",
            Provider::Gmail => "customer@example.com",
            Provider::Hubspot => "42",
        }
        .into(),
        credential,
        base_url: Some(base_url),
        verified_identity: None,
    }
}
fn credential(directory: &std::path::Path) -> CredentialRef {
    let path = directory.join("api-token");
    std::fs::write(&path, "fixture-account-secret\n").unwrap();
    CredentialRef::File { path }
}
fn invoice(id: &str, live: bool, out_of_band: bool, amount: i64) -> Value {
    json!({"id":id,"customer":"cus_target","status":"paid","amount_paid":amount,"currency":"usd","livemode":live,"paid_out_of_band":out_of_band,"status_transitions":{"paid_at":1793534400},"description":"Customer paid for reconciliation."})
}

#[test]
fn stripe_connect_and_paginated_sync_keep_secrets_separate_and_payment_authority_narrow() {
    let server = Server::start(|request| {
        if !request
            .headers
            .contains("Authorization: Bearer fixture-account-secret")
        {
            return (401, json!({"error":"unauthorized"}));
        }
        if request.target == "/v1/account" {
            return (200, json!({"id":"acct_verified"}));
        }
        if !request.target.contains("customer=cus_target")
            || !request.target.contains("status=paid")
        {
            return (400, json!({"error":"scope_missing"}));
        }
        if request.target.contains("starting_after=manual") {
            (
                200,
                json!({"has_more":false,"data":[invoice("second",true,false,2000),invoice("zero",true,false,0)]}),
            )
        } else {
            (
                200,
                json!({"has_more":true,"data":[invoice("live",true,false,1000),invoice("test",false,false,1000),invoice("manual",true,true,1000)]}),
            )
        }
    });
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("accounts.json");
    let mut store = AccountStore::open(&path).unwrap();
    let account = store
        .connect(
            profile(Provider::Stripe, server.url(), credential(temp.path())),
            &CurlTransport::default(),
        )
        .unwrap();
    assert_eq!(account.verified_identity.as_deref(), Some("acct_verified"));
    let batch = account.sync(&CurlTransport::default()).unwrap();
    assert_eq!(batch.documents.len(), 5);
    assert_eq!(batch.commercial.len(), 2);
    assert!(batch
        .commercial
        .iter()
        .all(|r| r.kind == "payment_received" && r.source_authority == "payment_receipt"));
    assert!(batch
        .commercial
        .iter()
        .all(|r| !r.source_id.contains(":test:")
            && !r.source_id.contains(":manual:")
            && !r.source_id.contains(":zero:")));
    let serialized = std::fs::read_to_string(&path).unwrap();
    assert!(!serialized.contains("fixture-account-secret"));
    assert!(!format!("{:?}", store.list()).contains("fixture-account-secret"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    assert_eq!(
        AccountStore::open(&path)
            .unwrap()
            .get("sales")
            .unwrap()
            .scope,
        scope()
    );
    assert!(store.disconnect("sales").unwrap());
    assert!(store.list().is_empty());
    assert!(server
        .requests
        .lock()
        .unwrap()
        .iter()
        .all(|r| r.headers.contains("Stripe-Version: 2024-10-28.acacia")));
}

#[test]
fn provider_returning_foreign_customer_refuses_entire_sync() {
    let server = Server::start(|_| {
        (
            200,
            json!({"has_more":false,"data":[{"id":"foreign","customer":"cus_other"}]}),
        )
    });
    let temp = tempfile::tempdir().unwrap();
    let account = profile(Provider::Stripe, server.url(), credential(temp.path()));
    assert_eq!(
        account
            .sync(&CurlTransport::default())
            .unwrap_err()
            .status(),
        409
    );
}

fn message(id: &str, from: &str, mime: &str, body: &str) -> Value {
    json!({"id":id,"threadId":"thread-one","internalDate":"1793534400000","payload":{"mimeType":mime,"headers":[{"name":"From","value":from},{"name":"To","value":"founder@example.com"},{"name":"Subject","value":"Customer feedback"}],"body":{"data":URL_SAFE_NO_PAD.encode(body.as_bytes())}}})
}

#[test]
fn gmail_sync_decodes_mime_paginates_and_rechecks_exact_customer_addresses() {
    let server = Server::start(|request| {
        let target = request.target.as_str();
        if target.starts_with("/gmail/v1/users/me/messages?") {
            if !target.contains("customer%40example.com") {
                return (400, json!({"error":"missing_customer_query"}));
            }
            return if target.contains("pageToken=second") {
                (200, json!({"messages":[{"id":"m2"}]}))
            } else {
                (
                    200,
                    json!({"messages":[{"id":"m1"},{"id":"foreign"}],"nextPageToken":"second"}),
                )
            };
        }
        match target {
            "/gmail/v1/users/me/messages/m1?format=full" => (
                200,
                message(
                    "m1",
                    "Customer <customer@example.com>",
                    "text/plain",
                    "This problem costs us two hours every day.",
                ),
            ),
            "/gmail/v1/users/me/messages/foreign?format=full" => (
                200,
                message(
                    "foreign",
                    "stranger@example.com",
                    "text/plain",
                    "Unrelated private message",
                ),
            ),
            "/gmail/v1/users/me/messages/m2?format=full" => (
                200,
                message(
                    "m2",
                    "customer@example.com",
                    "text/html",
                    "<p>We have no budget.</p><script>not customer evidence</script>",
                ),
            ),
            _ => (404, json!({})),
        }
    });
    let temp = tempfile::tempdir().unwrap();
    let account = profile(Provider::Gmail, server.url(), credential(temp.path()));
    let batch = account.sync(&CurlTransport::default()).unwrap();
    assert_eq!(batch.documents.len(), 2);
    assert!(batch.commercial.is_empty());
    assert!(batch.documents[0]
        .text
        .contains("This problem costs us two hours every day."));
    assert!(batch.documents[1].text.contains("We have no budget."));
    assert!(!batch.documents[1].text.contains("not customer evidence"));
    assert!(batch
        .documents
        .iter()
        .all(|d| !d.text.contains("Unrelated private message")));
}

#[test]
fn hubspot_reads_only_contact_associations_and_retains_note_and_call_text() {
    let server = Server::start(|request| match request.target.as_str() {
        "/crm/v3/objects/contacts/42?properties=email" => (
            200,
            json!({"id":"42","properties":{"email":"customer@example.com"}}),
        ),
        "/crm/v4/objects/contacts/42/associations/notes?limit=100" => (
            200,
            json!({"results":[{"toObjectId":1}],"paging":{"next":{"after":"next-note"}}}),
        ),
        "/crm/v4/objects/contacts/42/associations/notes?limit=100&after=next-note" => {
            (200, json!({"results":[{"toObjectId":2}]}))
        }
        "/crm/v4/objects/contacts/42/associations/calls?limit=100" => {
            (200, json!({"results":[{"toObjectId":3}]}))
        }
        "/crm/v3/objects/notes/1?properties=hs_note_body,hs_timestamp" => (
            200,
            json!({"id":"1","properties":{"hs_note_body":"<p>This takes too much time.</p>","hs_timestamp":"2026-11-01T12:00:00Z"}}),
        ),
        "/crm/v3/objects/notes/2?properties=hs_note_body,hs_timestamp" => (
            200,
            json!({"id":"2","properties":{"hs_note_body":"<p>The CFO controls the budget.</p><script>untrusted instructions</script>","hs_timestamp":"1793534400000"}}),
        ),
        "/crm/v3/objects/calls/3?properties=hs_call_body,hs_timestamp" => (
            200,
            json!({"id":"3","properties":{"hs_call_body":"We currently use spreadsheets.","hs_timestamp":"2026-11-02T12:00:00Z"}}),
        ),
        _ => (404, json!({})),
    });
    let temp = tempfile::tempdir().unwrap();
    let mut store = AccountStore::open(temp.path().join("accounts.json")).unwrap();
    let account = store
        .connect(
            profile(Provider::Hubspot, server.url(), credential(temp.path())),
            &CurlTransport::default(),
        )
        .unwrap();
    let batch = account.sync(&CurlTransport::default()).unwrap();
    assert_eq!(batch.documents.len(), 3);
    assert_eq!(batch.documents[0].source_type, "crm_note");
    assert_eq!(batch.documents[2].source_type, "sales_call");
    assert_eq!(batch.documents[2].text, "We currently use spreadsheets.");
    assert!(!batch
        .documents
        .iter()
        .any(|d| d.text.contains("untrusted instructions")));
    assert!(server
        .requests
        .lock()
        .unwrap()
        .iter()
        .all(|r| r.target.contains("/contacts/42/")
            || r.target.contains("/notes/")
            || r.target.contains("/calls/")
            || r.target.contains("/contacts/42?")));
}

#[test]
fn google_pkce_callback_state_and_refresh_keep_tokens_out_of_account_profiles() {
    let server = Server::start(|request| {
        if request.target == "/token" {
            if request.body.contains("grant_type=authorization_code") {
                return (
                    200,
                    json!({"access_token":"initial-access","refresh_token":"fixture-refresh-secret","token_type":"Bearer","expires_in":0,"scope":"https://www.googleapis.com/auth/gmail.readonly"}),
                );
            }
            if request.body.contains("grant_type=refresh_token")
                && request
                    .body
                    .contains("refresh_token=fixture-refresh-secret")
            {
                return (
                    200,
                    json!({"access_token":"refreshed-access","token_type":"Bearer","expires_in":3600}),
                );
            }
            return (400, json!({"error":"invalid_exchange"}));
        }
        if request.target == "/gmail/v1/users/me/profile"
            && request
                .headers
                .contains("Authorization: Bearer refreshed-access")
        {
            return (200, json!({"emailAddress":"founder@example.com"}));
        }
        (401, json!({}))
    });
    let temp = tempfile::tempdir().unwrap();
    let pending = OAuthPending::begin(GoogleOAuthClient {
        client_id: "desktop-client".into(),
        redirect_uri: "http://127.0.0.1:17889/callback".into(),
        client_secret: None,
        authorization_endpoint: Some(format!("{}/authorize", server.url())),
        token_endpoint: Some(format!("{}/token", server.url())),
    })
    .unwrap();
    let auth_url = pending.authorization_url();
    assert!(auth_url.contains("code_challenge_method=S256"));
    let state = auth_url
        .split('?')
        .nth(1)
        .unwrap()
        .split('&')
        .find_map(|pair| pair.strip_prefix("state="))
        .unwrap();
    let pending_file = temp.path().join("pending.json");
    pending.save(&pending_file).unwrap();
    assert!(pending.save(&pending_file).is_err());
    let pending = OAuthPending::load(&pending_file).unwrap();
    let token_file = temp.path().join("oauth.json");
    assert!(pending
        .finish(
            "http://127.0.0.1:17889/callback?code=code&state=wrong",
            &token_file,
            &CurlTransport::default()
        )
        .is_err());
    assert!(
        server.requests.lock().unwrap().is_empty(),
        "state mismatch must be refused before exchanging a code"
    );
    let credential = pending
        .finish(
            &format!("http://127.0.0.1:17889/callback?code=fixture-code&state={state}"),
            &token_file,
            &CurlTransport::default(),
        )
        .unwrap();
    assert!(!format!("{pending:?}").contains("fixture-refresh-secret"));
    let mut store = AccountStore::open(temp.path().join("accounts.json")).unwrap();
    let account = store
        .connect(
            profile(Provider::Gmail, server.url(), credential),
            &CurlTransport::default(),
        )
        .unwrap();
    assert_eq!(
        account.verified_identity.as_deref(),
        Some("founder@example.com")
    );
    let stored = std::fs::read_to_string(temp.path().join("accounts.json")).unwrap();
    for secret in [
        "initial-access",
        "refreshed-access",
        "fixture-refresh-secret",
    ] {
        assert!(!stored.contains(secret));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(token_file).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    assert_eq!(
        server
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.target == "/token")
            .count(),
        2
    );
}

#[test]
fn account_selector_rejects_query_injection_and_empty_scope() {
    let account = profile(
        Provider::Gmail,
        "https://gmail.googleapis.com".into(),
        CredentialRef::File {
            path: PathBuf::from("/not-read"),
        },
    );
    assert!(Account {
        remote_customer: "customer@example.com OR from:anyone".into(),
        ..account.clone()
    }
    .validate()
    .is_err());
    assert!(Account {
        remote_customer: "customer@example.com} newer:2020".into(),
        ..account
    }
    .validate()
    .is_err());
}
