//! Per-run model-provider credentials and the proxy that honors them.
//!
//! A model-driven session (a vendor CLI run, a desktop ACP run) never receives
//! the company's provider API key. The issuer mints a random session token
//! bound to one company, one run, and one upstream, with a short lifetime and
//! an optional token budget. The session talks to this process's
//! `/api/session-gateway/<upstream>/...` route with that token; the route
//! checks it, swaps in the real key, and forwards to a fixed upstream.
//!
//! Validity lives only in this process's memory, so:
//! - revoking at run end takes effect on the next request;
//! - a session killed with SIGKILL holds a token that dies at its expiry;
//! - if this process dies, every session token dies with it.
//!
//! Design: `docs/plans/2026-10-14-per-session-credentials-and-isolation.md`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use axum::body::{Body, Bytes};
use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use axum::{Json, Router};
use futures_util::StreamExt as _;
use rand::RngCore as _;
use serde_json::json;
use sha2::{Digest as _, Sha256};
use uuid::Uuid;

pub const ROUTE_PREFIX: &str = "/api/session-gateway";
const TOKEN_PREFIX: &str = "hsmst_";
const MAX_REQUEST_BYTES: usize = 32 * 1024 * 1024;
/// Upper bound on any session credential, whatever the caller asks for.
pub const MAX_SESSION_TTL: Duration = Duration::from_secs(60 * 60 + 60);
/// Operator token budget per session; unset or 0 means no budget.
pub const TOKEN_BUDGET_ENV: &str = "HSM_SESSION_GATEWAY_TOKEN_BUDGET";

/// A fixed model provider a session may reach.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Upstream {
    Anthropic,
    OpenAi,
    OpenRouter,
}

impl Upstream {
    pub fn slug(self) -> &'static str {
        match self {
            Self::Anthropic => "anthropic",
            Self::OpenAi => "openai",
            Self::OpenRouter => "openrouter",
        }
    }

    fn from_slug(slug: &str) -> Option<Self> {
        match slug {
            "anthropic" => Some(Self::Anthropic),
            "openai" => Some(Self::OpenAi),
            "openrouter" => Some(Self::OpenRouter),
            _ => None,
        }
    }

    /// Production origin plus API root. Overridable per upstream for a
    /// chained deployment (e.g. the compose credential gateway) and tests.
    fn default_base(self) -> &'static str {
        match self {
            Self::Anthropic => "https://api.anthropic.com",
            Self::OpenAi => "https://api.openai.com",
            Self::OpenRouter => "https://openrouter.ai/api",
        }
    }

    fn base_override_env(self) -> &'static str {
        match self {
            Self::Anthropic => "HSM_SESSION_GATEWAY_ANTHROPIC_UPSTREAM",
            Self::OpenAi => "HSM_SESSION_GATEWAY_OPENAI_UPSTREAM",
            Self::OpenRouter => "HSM_SESSION_GATEWAY_OPENROUTER_UPSTREAM",
        }
    }

    /// The only method/path pairs a session may call.
    fn allows(self, method: &Method, path: &str) -> bool {
        matches!(
            (self, method.as_str(), path),
            (
                Self::Anthropic,
                "POST",
                "/v1/messages" | "/v1/messages/count_tokens"
            ) | (
                Self::OpenAi | Self::OpenRouter,
                "POST",
                "/v1/chat/completions" | "/v1/responses"
            ) | (
                Self::Anthropic | Self::OpenAi | Self::OpenRouter,
                "GET",
                "/v1/models"
            )
        )
    }

    /// The session token, as the provider's own client would send it.
    fn presented_token(self, headers: &HeaderMap) -> Option<String> {
        let bearer = headers
            .get(axum::http::header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.strip_prefix("Bearer "))
            .map(str::trim);
        let api_key = match self {
            Self::Anthropic => headers
                .get("x-api-key")
                .and_then(|value| value.to_str().ok())
                .map(str::trim),
            Self::OpenAi | Self::OpenRouter => None,
        };
        api_key
            .or(bearer)
            .filter(|token| !token.is_empty())
            .map(str::to_owned)
    }

    fn upstream_auth(self, key: &str) -> Option<(HeaderName, HeaderValue)> {
        let value = match self {
            Self::Anthropic => HeaderValue::from_str(key).ok()?,
            Self::OpenAi | Self::OpenRouter => {
                HeaderValue::from_str(&format!("Bearer {key}")).ok()?
            }
        };
        let name = match self {
            Self::Anthropic => HeaderName::from_static("x-api-key"),
            Self::OpenAi | Self::OpenRouter => axum::http::header::AUTHORIZATION,
        };
        Some((name, value))
    }
}

/// What a session receives in place of the provider key.
#[derive(Clone, Debug)]
pub struct IssuedSessionCredential {
    pub credential_id: Uuid,
    pub upstream: Upstream,
    pub token: String,
    /// Absolute URL the session's client uses as its API root.
    pub base_url: String,
    pub expires_in: Duration,
}

struct Grant {
    credential_id: Uuid,
    company_id: Uuid,
    run_id: Uuid,
    upstream: Upstream,
    upstream_key: String,
    expires_at: Instant,
    token_budget: Option<u64>,
    tokens_used: Arc<AtomicU64>,
}

#[derive(Debug, PartialEq, Eq)]
enum Refusal {
    UnknownOrExpired,
    WrongUpstream,
    BudgetSpent,
}

/// Issues, honors, and revokes session credentials. One per process.
pub struct SessionCredentialIssuer {
    grants: Mutex<HashMap<[u8; 32], Grant>>,
    bases: HashMap<Upstream, String>,
    client: reqwest::Client,
}

impl SessionCredentialIssuer {
    fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Self {
        let bases = [Upstream::Anthropic, Upstream::OpenAi, Upstream::OpenRouter]
            .into_iter()
            .map(|upstream| {
                let base = get(upstream.base_override_env())
                    .map(|value| value.trim().trim_end_matches('/').to_owned())
                    .filter(|value| !value.is_empty())
                    .unwrap_or_else(|| upstream.default_base().to_owned());
                (upstream, base)
            })
            .collect();
        Self {
            grants: Mutex::new(HashMap::new()),
            bases,
            client: reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(15))
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap_or_else(|_| reqwest::Client::new()),
        }
    }

    /// Mint a credential for one run. `api_base` is this process's own URL
    /// as the session will reach it.
    #[allow(clippy::too_many_arguments)]
    pub fn issue(
        &self,
        company_id: Uuid,
        run_id: Uuid,
        upstream: Upstream,
        upstream_key: String,
        ttl: Duration,
        token_budget: Option<u64>,
        api_base: &str,
    ) -> IssuedSessionCredential {
        let ttl = ttl.min(MAX_SESSION_TTL);
        let mut raw = [0_u8; 24];
        rand::thread_rng().fill_bytes(&mut raw);
        let token = format!(
            "{TOKEN_PREFIX}{}",
            raw.iter().map(|b| format!("{b:02x}")).collect::<String>()
        );
        let credential_id = Uuid::new_v4();
        let mut grants = self.grants.lock().unwrap_or_else(|p| p.into_inner());
        let now = Instant::now();
        grants.retain(|_, grant| grant.expires_at > now);
        grants.insert(
            digest(&token),
            Grant {
                credential_id,
                company_id,
                run_id,
                upstream,
                upstream_key,
                expires_at: now + ttl,
                token_budget: token_budget.filter(|budget| *budget > 0),
                tokens_used: Arc::new(AtomicU64::new(0)),
            },
        );
        IssuedSessionCredential {
            credential_id,
            upstream,
            token,
            base_url: format!(
                "{}{ROUTE_PREFIX}/{}",
                api_base.trim_end_matches('/'),
                upstream.slug()
            ),
            expires_in: ttl,
        }
    }

    /// Revoke every credential issued to `run_id`. Returns how many died.
    pub fn revoke_run(&self, run_id: Uuid) -> usize {
        let mut grants = self.grants.lock().unwrap_or_else(|p| p.into_inner());
        let before = grants.len();
        grants.retain(|_, grant| grant.run_id != run_id);
        before - grants.len()
    }

    fn admit(
        &self,
        token: &str,
        upstream: Upstream,
    ) -> Result<(String, Arc<AtomicU64>, Uuid, Uuid, Uuid), Refusal> {
        let mut grants = self.grants.lock().unwrap_or_else(|p| p.into_inner());
        let key = digest(token);
        let Some(grant) = grants.get(&key) else {
            return Err(Refusal::UnknownOrExpired);
        };
        if grant.expires_at <= Instant::now() {
            grants.remove(&key);
            return Err(Refusal::UnknownOrExpired);
        }
        if grant.upstream != upstream {
            return Err(Refusal::WrongUpstream);
        }
        if grant
            .token_budget
            .is_some_and(|budget| grant.tokens_used.load(Ordering::Relaxed) >= budget)
        {
            return Err(Refusal::BudgetSpent);
        }
        Ok((
            grant.upstream_key.clone(),
            Arc::clone(&grant.tokens_used),
            grant.credential_id,
            grant.company_id,
            grant.run_id,
        ))
    }
}

fn digest(token: &str) -> [u8; 32] {
    Sha256::digest(token.as_bytes()).into()
}

/// The process-wide issuer, configured from the environment on first use.
pub fn issuer() -> &'static SessionCredentialIssuer {
    static ISSUER: OnceLock<SessionCredentialIssuer> = OnceLock::new();
    ISSUER.get_or_init(|| SessionCredentialIssuer::from_lookup(|name| std::env::var(name).ok()))
}

/// This process's API root as a local session reaches it.
pub fn api_base_for_sessions() -> String {
    [
        "HSM_SESSION_GATEWAY_BASE",
        "HSM_COMPANY_API_BASE",
        "HSM_API_URL",
        "HSM_CONSOLE_URL",
    ]
    .into_iter()
    .find_map(|name| {
        std::env::var(name)
            .ok()
            .filter(|value| !value.trim().is_empty())
    })
    .unwrap_or_else(|| "http://127.0.0.1:3847".to_owned())
    .trim()
    .trim_end_matches('/')
    .to_owned()
}

/// The operator's per-session token budget, if any.
pub fn configured_token_budget() -> Option<u64> {
    std::env::var(TOKEN_BUDGET_ENV)
        .ok()
        .and_then(|value| value.trim().parse::<u64>().ok())
        .filter(|budget| *budget > 0)
}

/// The proxy route, served with its own state outside the API-bearer layers:
/// a session must not hold the API bearer, and the session token is checked
/// on every request here instead.
pub fn router() -> Router {
    router_with(issuer())
}

fn router_with(issuer: &'static SessionCredentialIssuer) -> Router {
    Router::new()
        .route(
            &format!("{ROUTE_PREFIX}/:upstream/*path"),
            any(proxy).layer(DefaultBodyLimit::max(MAX_REQUEST_BYTES)),
        )
        .with_state(issuer)
}

const FORWARDED_REQUEST_HEADERS: &[&str] = &[
    "content-type",
    "accept",
    "anthropic-version",
    "anthropic-beta",
    "openai-beta",
];
const FORWARDED_RESPONSE_HEADERS: &[&str] = &[
    "content-type",
    "cache-control",
    "retry-after",
    "request-id",
    "x-request-id",
];

fn refuse(status: StatusCode, error: &str) -> Response {
    (
        status,
        Json(json!({ "error": { "type": error, "message": error } })),
    )
        .into_response()
}

async fn proxy(
    State(issuer): State<&'static SessionCredentialIssuer>,
    Path((upstream_slug, path)): Path<(String, String)>,
    method: Method,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let Some(upstream) = Upstream::from_slug(&upstream_slug) else {
        return refuse(StatusCode::NOT_FOUND, "unknown_upstream");
    };
    let path = format!("/{}", path.trim_start_matches('/'));
    if !upstream.allows(&method, &path) {
        return refuse(StatusCode::NOT_FOUND, "path_not_allowed");
    }
    let Some(token) = upstream.presented_token(&headers) else {
        return refuse(StatusCode::UNAUTHORIZED, "session_token_required");
    };
    let (upstream_key, tokens_used, credential_id, company_id, run_id) =
        match issuer.admit(&token, upstream) {
            Ok(admitted) => admitted,
            Err(Refusal::UnknownOrExpired) => {
                return refuse(StatusCode::UNAUTHORIZED, "session_token_invalid_or_expired")
            }
            Err(Refusal::WrongUpstream) => {
                return refuse(StatusCode::FORBIDDEN, "session_token_wrong_upstream")
            }
            Err(Refusal::BudgetSpent) => {
                return refuse(StatusCode::TOO_MANY_REQUESTS, "session_token_budget_spent")
            }
        };
    let Some((auth_name, auth_value)) = upstream.upstream_auth(&upstream_key) else {
        return refuse(StatusCode::BAD_GATEWAY, "upstream_credential_unusable");
    };
    let Some(base) = issuer.bases.get(&upstream) else {
        return refuse(StatusCode::BAD_GATEWAY, "upstream_not_configured");
    };

    let mut request = issuer
        .client
        .request(method.clone(), format!("{base}{path}"))
        .header(auth_name, auth_value);
    for name in FORWARDED_REQUEST_HEADERS {
        if let Some(value) = headers.get(*name) {
            request = request.header(*name, value);
        }
    }
    if method == Method::POST {
        request = request.body(body);
    }
    let upstream_response = match request.send().await {
        Ok(response) => response,
        Err(_) => return refuse(StatusCode::BAD_GATEWAY, "upstream_unreachable"),
    };

    tracing::info!(
        target: "hsm_worker_receipts",
        %credential_id, %company_id, %run_id,
        upstream = upstream.slug(), %path,
        status = upstream_response.status().as_u16(),
        "session gateway request"
    );

    let mut response = Response::builder().status(upstream_response.status());
    for name in FORWARDED_RESPONSE_HEADERS {
        if let Some(value) = upstream_response.headers().get(*name) {
            response = response.header(*name, value);
        }
    }
    let meter = UsageMeter::new(tokens_used);
    let stream = upstream_response.bytes_stream().map(move |chunk| {
        if let Ok(bytes) = &chunk {
            meter.observe(bytes);
        }
        chunk
    });
    response
        .body(Body::from_stream(stream))
        .unwrap_or_else(|_| refuse(StatusCode::BAD_GATEWAY, "response_build_failed"))
}

/// Counts tokens a response reports and charges them to the session when the
/// response ends (or is dropped). Usage keys differ by provider and streaming
/// responses repeat cumulative counts, so the meter keeps the largest value
/// seen per key and sums the keys.
struct UsageMeter {
    inner: Mutex<UsageScan>,
    tokens_used: Arc<AtomicU64>,
}

#[derive(Default)]
struct UsageScan {
    carry: String,
    maxima: HashMap<&'static str, u64>,
}

const USAGE_KEYS: &[&str] = &[
    "input_tokens",
    "output_tokens",
    "cache_creation_input_tokens",
    "cache_read_input_tokens",
    "prompt_tokens",
    "completion_tokens",
];

impl UsageMeter {
    fn new(tokens_used: Arc<AtomicU64>) -> Self {
        Self {
            inner: Mutex::new(UsageScan::default()),
            tokens_used,
        }
    }

    fn observe(&self, bytes: &[u8]) {
        let mut scan = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        scan.feed(bytes);
    }
}

impl Drop for UsageMeter {
    fn drop(&mut self) {
        let scan = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        self.tokens_used.fetch_add(scan.total(), Ordering::Relaxed);
    }
}

impl UsageScan {
    /// Bytes kept from the previous chunk so a key or number split across a
    /// chunk boundary is still read.
    const CARRY: usize = 96;

    fn feed(&mut self, bytes: &[u8]) {
        let text = format!("{}{}", self.carry, String::from_utf8_lossy(bytes));
        for key in USAGE_KEYS {
            let needle = format!("\"{key}\"");
            let mut from = 0;
            while let Some(found) = text[from..].find(&needle) {
                let after = from + found + needle.len();
                let digits: String = text[after..]
                    .trim_start_matches(|c: char| c == ':' || c.is_whitespace())
                    .chars()
                    .take_while(char::is_ascii_digit)
                    .collect();
                if let Ok(value) = digits.parse::<u64>() {
                    let entry = self.maxima.entry(key).or_insert(0);
                    *entry = (*entry).max(value);
                }
                from = after;
            }
        }
        let keep_from = text
            .char_indices()
            .rev()
            .nth(Self::CARRY - 1)
            .map_or(0, |(index, _)| index);
        self.carry = text[keep_from..].to_owned();
    }

    fn total(&self) -> u64 {
        self.maxima.values().sum()
    }
}

#[cfg(test)]
#[path = "session_gateway_tests.rs"]
mod tests;
