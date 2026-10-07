//! Company OS run admission that survives the API not listening yet.
//!
//! `hsm_console` can be briefly unreachable on `127.0.0.1:3847` while the
//! desktop is already sending work: the UI wins the launch race, launchd
//! restores a crashed process, or an update restarts it. A bare reqwest call
//! then fails with `error sending request for url (...)`, which names neither
//! the cause nor the fix.
//!
//! [`send_admission`] retries only failures that are safe to retry, waits on
//! `GET /api/company/health` between attempts instead of sleeping blind, and
//! reports the full error source chain when it gives up.

use std::error::Error as StdError;
use std::fmt;
use std::future::Future;
use std::time::Duration;

/// How long to wait for Company OS and how many times to send.
#[derive(Clone, Debug)]
pub struct ReadinessPolicy {
    /// Public readiness probe: 200 once the API and Postgres are up.
    pub health_url: String,
    /// Total time to wait for readiness across all attempts.
    pub ready_within: Duration,
    /// Sends of the admission request, including the first.
    pub max_attempts: u32,
}

impl ReadinessPolicy {
    /// Defaults for a Company OS API base such as `http://127.0.0.1:3847`.
    pub fn for_api_base(api_base: &str) -> Self {
        Self {
            health_url: format!("{}/api/company/health", api_base.trim_end_matches('/')),
            ready_within: Duration::from_secs(30),
            max_attempts: 3,
        }
    }
}

/// Whether the server may safely see the request twice.
///
/// A connection that was refused never reached the server, so it is always
/// retried. A connection dropped *after* the request went out may already
/// have admitted the run; only an idempotent request (one carrying a fixed
/// `external_run_id`, which the server deduplicates) may be resent then.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Replay {
    Idempotent,
    NotIdempotent,
}

/// Admission failed without any HTTP response from Company OS.
#[derive(Debug)]
pub struct AdmissionTransportError {
    pub attempts: u32,
    /// The last request's error with every `source()` joined by `": "`.
    pub chain: String,
    /// Whether the readiness probe ever answered 200.
    pub became_ready: bool,
}

impl fmt::Display for AdmissionTransportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = if self.became_ready {
            "Company OS was reachable but the request still failed"
        } else {
            "Company OS did not become ready"
        };
        write!(
            f,
            "{state} after {} attempt(s): {}",
            self.attempts, self.chain
        )
    }
}

impl StdError for AdmissionTransportError {}

/// `err` followed by each of its sources, joined by `": "`.
///
/// reqwest's own `Display` (and `{:#}`) stops at "error sending request for
/// url (...)"; the actionable part ("tcp connect error: Connection refused")
/// lives only in the source chain.
pub fn error_chain(err: &(dyn StdError + 'static)) -> String {
    let mut out = err.to_string();
    let mut source = err.source();
    while let Some(cause) = source {
        let text = cause.to_string();
        if !out.ends_with(&text) {
            out.push_str(": ");
            out.push_str(&text);
        }
        source = cause.source();
    }
    out
}

/// Send an admission request, waiting for Company OS when it is unreachable.
///
/// `send` builds and sends the request; it is called once per attempt. Any
/// HTTP response, including 4xx/5xx, is returned unchanged: the server
/// answered, so the caller handles it as before. Only transport failures are
/// retried, and only as `replay` allows.
pub async fn send_admission<F, Fut>(
    client: &reqwest::Client,
    policy: &ReadinessPolicy,
    replay: Replay,
    mut send: F,
) -> Result<reqwest::Response, AdmissionTransportError>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<reqwest::Response, reqwest::Error>>,
{
    let deadline = tokio::time::Instant::now() + policy.ready_within;
    let mut became_ready = false;
    let mut attempts = 0;
    loop {
        attempts += 1;
        let err = match send().await {
            Ok(response) => return Ok(response),
            Err(err) => err,
        };
        let retryable = err.is_connect() || replay == Replay::Idempotent;
        let give_up = |became_ready| AdmissionTransportError {
            attempts,
            chain: error_chain(&err),
            became_ready,
        };
        if !retryable || attempts >= policy.max_attempts {
            return Err(give_up(became_ready));
        }
        if !wait_until_ready(client, &policy.health_url, deadline).await {
            return Err(give_up(became_ready));
        }
        became_ready = true;
    }
}

/// Poll the health probe with backoff until it answers 200 or `deadline`.
async fn wait_until_ready(
    client: &reqwest::Client,
    health_url: &str,
    deadline: tokio::time::Instant,
) -> bool {
    let mut delay = Duration::from_millis(200);
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return false;
        }
        let probe = client
            .get(health_url)
            .timeout(remaining.min(Duration::from_secs(2)))
            .send()
            .await;
        if probe.is_ok_and(|response| response.status().is_success()) {
            return true;
        }
        tokio::time::sleep(delay.min(remaining)).await;
        delay = (delay * 2).min(Duration::from_secs(2));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{http::StatusCode, routing::get, routing::post, Router};
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::Arc;

    fn policy(base: &str, ready_within: Duration) -> ReadinessPolicy {
        ReadinessPolicy {
            ready_within,
            ..ReadinessPolicy::for_api_base(base)
        }
    }

    /// A port with nothing listening on it (bound, read, released).
    fn free_addr() -> std::net::SocketAddr {
        let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        probe.local_addr().unwrap()
    }

    /// Serve `/api/company/health` (200) and a counting admission route.
    fn company_os(admissions: Arc<AtomicU32>, admit: StatusCode) -> Router {
        Router::new()
            .route("/api/company/health", get(|| async { "ok" }))
            .route(
                "/agent-runs",
                post(move || {
                    let admissions = admissions.clone();
                    async move {
                        admissions.fetch_add(1, Ordering::SeqCst);
                        (admit, "admitted")
                    }
                }),
            )
    }

    fn post_admission(
        client: &reqwest::Client,
        url: String,
    ) -> impl FnMut() -> std::pin::Pin<
        Box<dyn Future<Output = Result<reqwest::Response, reqwest::Error>> + Send>,
    > {
        let client = client.clone();
        move || Box::pin(client.post(url.clone()).send())
    }

    #[tokio::test]
    async fn waits_for_a_server_that_starts_late_and_admits_once() {
        let addr = free_addr();
        let base = format!("http://{addr}");
        let admissions = Arc::new(AtomicU32::new(0));
        let app = company_os(admissions.clone(), StatusCode::CREATED);
        let server = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(700)).await;
            let listener = tokio::net::TcpListener::bind(addr).await.unwrap();
            axum::serve(listener, app).await
        });

        let client = reqwest::Client::new();
        let response = send_admission(
            &client,
            &policy(&base, Duration::from_secs(10)),
            Replay::NotIdempotent,
            post_admission(&client, format!("{base}/agent-runs")),
        )
        .await
        .expect("admission must succeed once Company OS is listening");
        server.abort();

        assert_eq!(response.status(), reqwest::StatusCode::CREATED);
        assert_eq!(
            admissions.load(Ordering::SeqCst),
            1,
            "exactly one admission"
        );
    }

    #[tokio::test]
    async fn reports_the_connect_cause_when_company_os_never_comes_up() {
        let base = format!("http://{}", free_addr());
        let client = reqwest::Client::new();
        let err = send_admission(
            &client,
            &policy(&base, Duration::from_millis(600)),
            Replay::Idempotent,
            post_admission(&client, format!("{base}/agent-runs")),
        )
        .await
        .expect_err("nothing is listening");

        let message = err.to_string();
        assert!(!err.became_ready, "{message}");
        assert!(
            message.starts_with("Company OS did not become ready"),
            "{message}"
        );
        assert!(
            message.contains("Connection refused"),
            "cause must be named: {message}"
        );
    }

    #[tokio::test]
    async fn an_http_error_is_returned_unchanged_and_not_retried() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let admissions = Arc::new(AtomicU32::new(0));
        let app = company_os(admissions.clone(), StatusCode::BAD_REQUEST);
        let server = tokio::spawn(async move { axum::serve(listener, app).await });

        let client = reqwest::Client::new();
        let response = send_admission(
            &client,
            &policy(&base, Duration::from_secs(5)),
            Replay::Idempotent,
            post_admission(&client, format!("{base}/agent-runs")),
        )
        .await
        .expect("an HTTP answer is not a transport failure");
        server.abort();

        assert_eq!(response.status(), reqwest::StatusCode::BAD_REQUEST);
        assert_eq!(admissions.load(Ordering::SeqCst), 1);
    }

    /// Accepts each connection, reads the request, counts it, then hangs up
    /// without answering: the request reached the server, the reply did not.
    async fn drop_after_receiving(seen: Arc<AtomicU32>) -> std::net::SocketAddr {
        use tokio::io::AsyncReadExt;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut buf = [0u8; 1024];
                let _ = socket.read(&mut buf).await;
                seen.fetch_add(1, Ordering::SeqCst);
            }
        });
        addr
    }

    #[tokio::test]
    async fn a_request_that_may_have_landed_is_not_resent_unless_idempotent() {
        let seen = Arc::new(AtomicU32::new(0));
        let addr = drop_after_receiving(seen.clone()).await;
        let client = reqwest::Client::new();
        let err = send_admission(
            &client,
            &policy(&format!("http://{addr}"), Duration::from_secs(2)),
            Replay::NotIdempotent,
            post_admission(&client, format!("http://{addr}/agent-runs")),
        )
        .await
        .expect_err("the server never answers");

        assert_eq!(err.attempts, 1, "{err}");
        assert_eq!(
            seen.load(Ordering::SeqCst),
            1,
            "a non-idempotent request is sent once"
        );
    }
}
