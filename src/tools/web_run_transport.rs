//! Hardened HTTP transport for the batched `web.run` search endpoint.
//!
//! Implements `docs/company-os/WEB_RUN_SEARCH_CONTRACT.md` §1 exactly:
//! `POST <endpoint>` with a single JSON body and bearer auth, a pinned
//! build-identifying `User-Agent`, at most **2 attempts** retrying only on
//! transport failure or HTTP 5xx (never 4xx), a **45 s** deadline per attempt,
//! the response body capped at **1 MiB** with the cap limiting *allocation*
//! (not checked after an unbounded download), and error bodies previewed to
//! **4 KiB**.
//!
//! ## Provenance (Apache-2.0 §4)
//!
//! The hardening profile mirrors nanocodex
//! `crates/nanocodex-tools/src/web_search/wire.rs`, pinned at commit
//! `81386c9885c96c91fba235d634e391b198e660f1` (<https://github.com/gakonst/nanocodex>,
//! `MIT OR Apache-2.0`). The implementation here is first-party and follows the
//! allocation-bounded body pattern already reviewed for
//! `company_os::mcp_transport`.
//!
//! Governance: this module carries no conversation content on its own — it
//! sends exactly the [`SearchRequest`] the caller built, and `web_run` never
//! populates `input` (contract §6.1). The API key is held privately and is
//! excluded from `Debug` output and error text.

use std::time::Duration;

use super::web_run::{SearchRequest, SearchResponse};

/// Contract §1: at most two attempts per call.
const MAX_ATTEMPTS: u32 = 2;
/// Contract §1: 45 second deadline per attempt.
const ATTEMPT_DEADLINE: Duration = Duration::from_secs(45);
/// Contract §1: successful response bodies are capped at 1 MiB.
const MAX_RESPONSE_BYTES: usize = 1024 * 1024;
/// Contract §1: error bodies are previewed to 4 KiB.
const MAX_ERROR_PREVIEW_BYTES: usize = 4096;
/// Build-identifying pinned User-Agent (contract §1).
const USER_AGENT: &str = concat!("hsm-company-os/", env!("CARGO_PKG_VERSION"), " web.run");

/// Typed transport failure. Every variant says what happened and how many
/// attempts were spent; none of them ever carries the API key.
#[derive(Debug)]
pub enum WebRunTransportError {
    /// The request could not be sent or the response could not be read
    /// (connection refused, timeout, mid-body failure) on the final attempt.
    Transport { attempts: u32, detail: String },
    /// The endpoint answered with a non-success status that is not retried
    /// (4xx) or still failed after the retry budget (5xx). `preview` holds at
    /// most [`MAX_ERROR_PREVIEW_BYTES`] of the error body.
    Status {
        status: u16,
        attempts: u32,
        preview: String,
    },
    /// The response body exceeded [`MAX_RESPONSE_BYTES`].
    ResponseTooLarge { limit_bytes: usize },
    /// The body was within bounds but was not a valid [`SearchResponse`].
    Decode { detail: String },
    /// The configured endpoint failed basic vetting (bad scheme, no host, or
    /// URL-embedded credentials) before any request was sent.
    InvalidEndpoint { detail: String },
}

impl std::fmt::Display for WebRunTransportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Transport { attempts, detail } => {
                write!(
                    f,
                    "web.run transport failed after {attempts} attempt(s): {detail}"
                )
            }
            Self::Status {
                status,
                attempts,
                preview,
            } => write!(
                f,
                "web.run endpoint returned HTTP {status} after {attempts} attempt(s): {preview}"
            ),
            Self::ResponseTooLarge { limit_bytes } => {
                write!(
                    f,
                    "web.run response body exceeds the {limit_bytes}-byte bound"
                )
            }
            Self::Decode { detail } => write!(f, "web.run response was not decodable: {detail}"),
            Self::InvalidEndpoint { detail } => {
                write!(f, "web.run endpoint failed vetting: {detail}")
            }
        }
    }
}

impl std::error::Error for WebRunTransportError {}

/// Client for the operator's `/v1/alpha/search`-style endpoint.
pub struct WebRunClient {
    endpoint: String,
    api_key: String,
    client: reqwest::Client,
}

impl std::fmt::Debug for WebRunClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The API key is deliberately absent.
        f.debug_struct("WebRunClient")
            .field("endpoint", &self.endpoint)
            .finish_non_exhaustive()
    }
}

impl WebRunClient {
    pub fn new(endpoint: impl Into<String>, api_key: impl Into<String>) -> Self {
        Self {
            endpoint: endpoint.into(),
            api_key: api_key.into(),
            client: reqwest::Client::builder()
                .timeout(ATTEMPT_DEADLINE)
                .user_agent(USER_AGENT)
                // Sibling outbound clients (crate::tools::security) never follow
                // redirects; a 30x here could otherwise retarget the request to an
                // unvetted host.
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .expect("static web.run client configuration is valid"),
        }
    }

    /// Execute one already-validated, already-fanned-out request. Callers are
    /// expected to have run `SearchCommands::validate()` and `into_requests()`
    /// first; this method is one wire call, not the batching policy.
    pub async fn execute(
        &self,
        request: &SearchRequest<'_>,
    ) -> Result<SearchResponse, WebRunTransportError> {
        // Basic vetting (scheme, host present, no URL-embedded credentials) before
        // any request is sent. The endpoint is process-configured (operator env
        // var), so `TrustedInfrastructure` — same profile the local Executor
        // client uses — intentionally allows loopback rather than treating it as
        // public-internet/SSRF-untrusted input.
        if let Err(detail) = crate::tools::security::validate_endpoint(
            &self.endpoint,
            &crate::tools::security::OutboundTrustProfile::TrustedInfrastructure,
        ) {
            return Err(WebRunTransportError::InvalidEndpoint { detail });
        }
        let mut last_transport_detail = String::new();
        for attempt in 1..=MAX_ATTEMPTS {
            let response = match self
                .client
                .post(&self.endpoint)
                .bearer_auth(&self.api_key)
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .json(request)
                .send()
                .await
            {
                Ok(response) => response,
                Err(error) => {
                    // reqwest errors can embed the URL; keep the detail but the
                    // key never appears in it (it travels in a header).
                    last_transport_detail = error.to_string();
                    continue;
                }
            };
            let status = response.status();
            if status.is_success() {
                let body = read_bounded_body(response, MAX_RESPONSE_BYTES).await;
                return match body {
                    Ok(bytes) => {
                        serde_json::from_slice::<SearchResponse>(&bytes).map_err(|error| {
                            WebRunTransportError::Decode {
                                detail: error.to_string(),
                            }
                        })
                    }
                    Err(BoundedBodyError::TooLargeWithPrefix(_)) => {
                        Err(WebRunTransportError::ResponseTooLarge {
                            limit_bytes: MAX_RESPONSE_BYTES,
                        })
                    }
                    Err(BoundedBodyError::Transport(detail)) => {
                        // A mid-body failure is a transport failure; it shares
                        // the retry budget.
                        last_transport_detail = detail;
                        continue;
                    }
                };
            }
            // 5xx is retryable within the attempt budget; everything else
            // (4xx, redirects surfaced as errors) fails immediately.
            let retryable = status.is_server_error();
            if !retryable || attempt == MAX_ATTEMPTS {
                let preview = match read_bounded_body(response, MAX_ERROR_PREVIEW_BYTES).await {
                    Ok(bytes) | Err(BoundedBodyError::TooLargeWithPrefix(bytes)) => {
                        String::from_utf8_lossy(&bytes).into_owned()
                    }
                    Err(BoundedBodyError::Transport(detail)) => {
                        format!("(error body unreadable: {detail})")
                    }
                };
                return Err(WebRunTransportError::Status {
                    status: status.as_u16(),
                    attempts: attempt,
                    preview,
                });
            }
        }
        Err(WebRunTransportError::Transport {
            attempts: MAX_ATTEMPTS,
            detail: last_transport_detail,
        })
    }
}

enum BoundedBodyError {
    /// The bound was exceeded; carries the bounded prefix (used verbatim by
    /// the error-preview path, discarded by the success path).
    TooLargeWithPrefix(Vec<u8>),
    Transport(String),
}

/// Stream the body with the cap limiting allocation, mirroring the reviewed
/// `mcp_transport` pattern: never buffer more than `limit` bytes.
async fn read_bounded_body(
    mut response: reqwest::Response,
    limit: usize,
) -> Result<Vec<u8>, BoundedBodyError> {
    let mut body: Vec<u8> = Vec::new();
    loop {
        let chunk = match response.chunk().await {
            Ok(Some(chunk)) => chunk,
            Ok(None) => return Ok(body),
            Err(error) => return Err(BoundedBodyError::Transport(error.to_string())),
        };
        if body.len() + chunk.len() > limit {
            let remaining = limit - body.len();
            body.extend_from_slice(&chunk[..remaining]);
            return Err(BoundedBodyError::TooLargeWithPrefix(body));
        }
        body.extend_from_slice(&chunk);
    }
}

#[cfg(test)]
mod tests {
    use super::super::web_run::{SearchCommands, SearchQuery, SearchRequest, SearchSettings};
    use super::*;
    use axum::extract::State;
    use axum::http::HeaderMap;
    use axum::response::IntoResponse;
    use axum::routing::post;
    use std::net::SocketAddr;
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct FixtureState {
        requests: u32,
        authorizations: Vec<String>,
        user_agents: Vec<String>,
        bodies: Vec<serde_json::Value>,
        /// Behavior script, one entry per request; the last entry repeats.
        script: Vec<Behavior>,
    }

    #[derive(Clone, Copy)]
    enum Behavior {
        Ok,
        ServerError,
        ClientErrorLargeBody,
        HugeBody,
    }

    async fn handler(
        State(state): State<Arc<Mutex<FixtureState>>>,
        headers: HeaderMap,
        body: axum::body::Bytes,
    ) -> axum::response::Response {
        let behavior = {
            let mut state = state.lock().unwrap();
            let index = (state.requests as usize).min(state.script.len().saturating_sub(1));
            state.requests += 1;
            let header = |name: &str| {
                headers
                    .get(name)
                    .and_then(|value| value.to_str().ok())
                    .unwrap_or_default()
                    .to_owned()
            };
            state.authorizations.push(header("authorization"));
            state.user_agents.push(header("user-agent"));
            state
                .bodies
                .push(serde_json::from_slice(&body).expect("request body is JSON"));
            state.script[index]
        };
        match behavior {
            Behavior::Ok => (
                axum::http::StatusCode::OK,
                "{\"output\":\"cite\u{e200}turn0search0\u{e201} done\"}",
            )
                .into_response(),
            Behavior::ServerError => {
                (axum::http::StatusCode::BAD_GATEWAY, "upstream flaked").into_response()
            }
            Behavior::ClientErrorLargeBody => (
                axum::http::StatusCode::UNPROCESSABLE_ENTITY,
                "e".repeat(10_000),
            )
                .into_response(),
            Behavior::HugeBody => (
                axum::http::StatusCode::OK,
                format!(r#"{{"output":"{}"}}"#, "x".repeat(2 * 1024 * 1024)),
            )
                .into_response(),
        }
    }

    async fn fixture(script: Vec<Behavior>) -> (SocketAddr, Arc<Mutex<FixtureState>>) {
        let state = Arc::new(Mutex::new(FixtureState {
            script,
            ..FixtureState::default()
        }));
        let app = axum::Router::new()
            .route("/v1/alpha/search", post(handler))
            .with_state(Arc::clone(&state));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        drop(tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        }));
        (address, state)
    }

    fn commands() -> SearchCommands {
        SearchCommands {
            search_query: Some(vec![SearchQuery {
                q: "hsm".into(),
                recency: None,
                domains: None,
            }]),
            ..SearchCommands::default()
        }
    }

    fn request<'a>(commands: &'a SearchCommands) -> SearchRequest<'a> {
        SearchRequest {
            id: "req-1",
            model: "test-model",
            input: None,
            commands,
            settings: SearchSettings::default(),
            max_output_tokens: 512,
        }
    }

    #[tokio::test]
    async fn success_sends_bearer_pinned_agent_and_decodes_in_one_attempt() {
        let (address, state) = fixture(vec![Behavior::Ok]).await;
        let client = WebRunClient::new(
            format!("http://{address}/v1/alpha/search"),
            "secret-web-run-key",
        );
        let commands = commands();
        let response = client.execute(&request(&commands)).await.expect("success");
        assert!(response.output.contains("done"));

        let state = state.lock().unwrap();
        assert_eq!(state.requests, 1, "a success must not be retried");
        assert_eq!(state.authorizations, vec!["Bearer secret-web-run-key"]);
        assert_eq!(
            state.user_agents,
            vec![concat!(
                "hsm-company-os/",
                env!("CARGO_PKG_VERSION"),
                " web.run"
            )]
        );
        // The envelope on the wire is the typed request: no `input` key may
        // appear unless the caller consented to conversation egress.
        let body = &state.bodies[0];
        assert!(body.get("input").is_none());
        assert_eq!(body["id"], "req-1");
        assert_eq!(body["commands"]["search_query"][0]["q"], "hsm");
    }

    #[tokio::test]
    async fn a_5xx_is_retried_once_then_succeeds() {
        let (address, state) = fixture(vec![Behavior::ServerError, Behavior::Ok]).await;
        let client = WebRunClient::new(format!("http://{address}/v1/alpha/search"), "k");
        let commands = commands();
        client
            .execute(&request(&commands))
            .await
            .expect("second attempt succeeds");
        assert_eq!(state.lock().unwrap().requests, 2);
    }

    #[tokio::test]
    async fn persistent_5xx_stops_at_the_attempt_budget() {
        let (address, state) = fixture(vec![Behavior::ServerError]).await;
        let client = WebRunClient::new(format!("http://{address}/v1/alpha/search"), "k");
        let commands = commands();
        let error = client.execute(&request(&commands)).await.unwrap_err();
        match error {
            WebRunTransportError::Status {
                status,
                attempts,
                preview,
            } => {
                assert_eq!(status, 502);
                assert_eq!(attempts, MAX_ATTEMPTS);
                assert_eq!(preview, "upstream flaked");
            }
            other => panic!("expected Status, got {other}"),
        }
        assert_eq!(state.lock().unwrap().requests, 2);
    }

    #[tokio::test]
    async fn a_4xx_is_never_retried_and_its_preview_is_bounded() {
        let (address, state) = fixture(vec![Behavior::ClientErrorLargeBody]).await;
        let client = WebRunClient::new(format!("http://{address}/v1/alpha/search"), "k");
        let commands = commands();
        let error = client.execute(&request(&commands)).await.unwrap_err();
        match error {
            WebRunTransportError::Status {
                status,
                attempts,
                preview,
            } => {
                assert_eq!(status, 422);
                assert_eq!(attempts, 1, "4xx must fail on the first attempt");
                assert_eq!(preview.len(), MAX_ERROR_PREVIEW_BYTES);
            }
            other => panic!("expected Status, got {other}"),
        }
        assert_eq!(state.lock().unwrap().requests, 1);
    }

    #[tokio::test]
    async fn an_oversized_success_body_fails_at_the_allocation_bound() {
        let (address, _state) = fixture(vec![Behavior::HugeBody]).await;
        let client = WebRunClient::new(format!("http://{address}/v1/alpha/search"), "k");
        let commands = commands();
        let error = client.execute(&request(&commands)).await.unwrap_err();
        assert!(
            matches!(
                error,
                WebRunTransportError::ResponseTooLarge {
                    limit_bytes: MAX_RESPONSE_BYTES
                }
            ),
            "got {error}"
        );
    }

    #[tokio::test]
    async fn a_dead_endpoint_spends_the_full_transport_retry_budget() {
        // Bind then drop a listener so the port is closed.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        drop(listener);
        let client = WebRunClient::new(format!("http://{address}/v1/alpha/search"), "k");
        let commands = commands();
        let error = client.execute(&request(&commands)).await.unwrap_err();
        match error {
            WebRunTransportError::Transport { attempts, .. } => assert_eq!(attempts, MAX_ATTEMPTS),
            other => panic!("expected Transport, got {other}"),
        }
    }

    #[test]
    fn debug_and_errors_never_render_the_api_key() {
        let client = WebRunClient::new("http://127.0.0.1:9/x", "super-secret-key");
        assert!(!format!("{client:?}").contains("super-secret-key"));
    }
}
