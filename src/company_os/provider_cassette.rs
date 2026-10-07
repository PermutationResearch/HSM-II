//! Provider cassette recording for governed HTTP egress.
//!
//! A cassette is a redacted record of one real provider request/response pair,
//! keyed so a later replay can find it without re-issuing the call. Recording is
//! opt-in: [`CASSETTE_DIR_ENV`] both enables it and names the destination
//! directory. Unset means cleanly disabled — never a refusal.
//!
//! Two invariants hold the design together.
//!
//! - **A cassette never carries a credential.** The caller passes the URL as it
//!   stood before credential resolution, sensitive query parameters are replaced
//!   by name, userinfo is stripped, and every recorded value passes through the
//!   governance redactors.
//! - **Recording is evidence, not control flow.** A failed write is logged and
//!   dropped; it never fails the provider call that produced it.

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::governed_effect::canonical_digest;
use super::work_package_governance::{redact_secret_text, redact_value};

/// Enables cassette recording and names the destination directory.
pub(crate) const CASSETTE_DIR_ENV: &str = "HSM_PROVIDER_CASSETTE_DIR";

const REDACTED: &str = "[redacted]";

/// Response headers a replay or a rate-limit harness actually needs. Anything
/// not named here is dropped rather than redacted, so a provider header added
/// upstream cannot start leaking into cassettes by default.
const RECORDED_RESPONSE_HEADERS: &[&str] = &[
    "content-type",
    "retry-after",
    "ratelimit-limit",
    "ratelimit-remaining",
    "ratelimit-reset",
    "x-ratelimit-limit",
    "x-ratelimit-remaining",
    "x-ratelimit-reset",
];

/// Query parameters whose values are replaced wholesale before a URL is
/// recorded or keyed. `api_key_query` authentication rewrites the outbound URL
/// with the live secret, so name-based scrubbing backs up the call-site rule
/// that the pre-credential URL is the one handed to this module.
const SENSITIVE_QUERY_PARAMS: &[&str] = &[
    "access_token",
    "api_key",
    "apikey",
    "auth",
    "client_secret",
    "key",
    "password",
    "secret",
    "sig",
    "signature",
    "token",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct CassetteRequest {
    pub method: String,
    pub url: String,
    pub body: Value,
    /// Whether the call carried an `Idempotency-Key`. The key itself is a
    /// per-call nonce: recording its value would put a fresh string in every
    /// cassette, and keying on it would mean no cassette ever matched.
    pub idempotency_key_present: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct CassetteResponse {
    pub status: u16,
    pub headers: BTreeMap<String, String>,
    pub body: Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Cassette {
    pub key: String,
    pub recorded_at: String,
    pub tool_key: String,
    pub request: CassetteRequest,
    pub response: CassetteResponse,
}

/// The recording destination, or `None` when recording is disabled.
pub(crate) fn cassette_dir() -> Option<PathBuf> {
    let raw = std::env::var(CASSETTE_DIR_ENV).ok()?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(PathBuf::from(trimmed))
}

/// Strip userinfo and replace sensitive query values, then redact what is left.
pub(crate) fn scrub_url(raw: &str) -> String {
    let Ok(mut parsed) = url::Url::parse(raw) else {
        return redact_secret_text(raw);
    };
    let _ = parsed.set_username("");
    let _ = parsed.set_password(None);

    let pairs: Vec<(String, String)> = parsed
        .query_pairs()
        .map(|(key, value)| {
            let name = key.into_owned();
            if SENSITIVE_QUERY_PARAMS.contains(&name.to_ascii_lowercase().as_str()) {
                (name, REDACTED.to_string())
            } else {
                let scrubbed = redact_secret_text(value.as_ref());
                (name, scrubbed)
            }
        })
        .collect();

    if pairs.is_empty() {
        parsed.set_query(None);
    } else {
        let mut serializer = parsed.query_pairs_mut();
        serializer.clear();
        for (name, value) in &pairs {
            serializer.append_pair(name, value);
        }
        serializer.finish();
    }
    redact_secret_text(parsed.as_str())
}

/// The lookup key for a request. Recorder and replayer both call this, so the
/// scrubbing lives inside rather than at either call site: a key computed from
/// a live URL and one computed from an already-scrubbed URL must agree.
pub(crate) fn match_key(method: &str, url: &str, body: &Value) -> String {
    canonical_digest(&json!({
        "method": method.to_ascii_uppercase(),
        "url": scrub_url(url),
        "body": redact_value(body),
    }))
}

/// Keep only allowlisted response headers, lowercased.
pub(crate) fn recorded_headers(headers: &reqwest::header::HeaderMap) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for name in RECORDED_RESPONSE_HEADERS {
        if let Some(value) = headers.get(*name).and_then(|value| value.to_str().ok()) {
            out.insert((*name).to_string(), redact_secret_text(value));
        }
    }
    out
}

fn response_body_value(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or_else(|_| Value::String(text.to_string()))
}

impl Cassette {
    pub(crate) fn new(
        tool_key: &str,
        method: &str,
        url: &str,
        body: &Map<String, Value>,
        idempotency_key_present: bool,
        status: u16,
        headers: BTreeMap<String, String>,
        response_text: &str,
    ) -> Self {
        let body = Value::Object(body.clone());
        let key = match_key(method, url, &body);
        Self {
            key,
            recorded_at: chrono::Utc::now().to_rfc3339(),
            tool_key: tool_key.to_string(),
            request: CassetteRequest {
                method: method.to_ascii_uppercase(),
                url: scrub_url(url),
                body: redact_value(&body),
                idempotency_key_present,
            },
            response: CassetteResponse {
                status,
                headers,
                body: redact_value(&response_body_value(response_text)),
            },
        }
    }

    /// `<dir>/<tool key>/<digest>.json`.
    pub(crate) fn path_within(&self, dir: &Path) -> PathBuf {
        let digest = self.key.rsplit(':').next().unwrap_or(self.key.as_str());
        dir.join(sanitize_component(&self.tool_key))
            .join(format!("{}.json", sanitize_component(digest)))
    }
}

/// A run of two or more dots can form a traversal component, so runs collapse
/// to `_` while a single dot survives — tool keys are dotted by convention.
fn collapse_dot_runs(input: &str) -> String {
    fn flush(dots: usize, out: &mut String) {
        match dots {
            0 => {}
            1 => out.push('.'),
            _ => out.push('_'),
        }
    }
    let mut out = String::with_capacity(input.len());
    let mut dots = 0usize;
    for c in input.chars() {
        if c == '.' {
            dots += 1;
            continue;
        }
        flush(dots, &mut out);
        dots = 0;
        out.push(c);
    }
    flush(dots, &mut out);
    out
}

fn sanitize_component(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = collapse_dot_runs(&cleaned).trim_matches('.').to_string();
    if trimmed.is_empty() {
        "unnamed".to_string()
    } else {
        trimmed.chars().take(120).collect()
    }
}

/// Record one governed provider exchange, if recording is enabled.
///
/// Never returns an error: a cassette is evidence about a call that already
/// happened, so a write failure is logged and dropped rather than propagated
/// into the caller's result.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn record_best_effort(
    tool_key: &str,
    method: &str,
    url: &str,
    body: &Map<String, Value>,
    idempotency_key_present: bool,
    status: u16,
    headers: BTreeMap<String, String>,
    response_text: &str,
) {
    let Some(dir) = cassette_dir() else {
        return;
    };
    let cassette = Cassette::new(
        tool_key,
        method,
        url,
        body,
        idempotency_key_present,
        status,
        headers,
        response_text,
    );
    if let Err(error) = write_cassette(&dir, &cassette).await {
        tracing::warn!(
            target: "hsm.provider_cassette",
            tool_key,
            %error,
            "provider cassette write failed; the provider call is unaffected"
        );
    }
}

async fn write_cassette(dir: &Path, cassette: &Cassette) -> Result<PathBuf, String> {
    let path = cassette.path_within(dir);
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|error| error.to_string())?;
    }
    let encoded = serde_json::to_vec_pretty(cassette).map_err(|error| error.to_string())?;
    tokio::fs::write(&path, encoded)
        .await
        .map_err(|error| error.to_string())?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &str = "sk_live_51H8xQZ2eZvKYlo2CkQm4Xr7bNvT9wA3dYpLs";

    fn body_with_secret() -> Map<String, Value> {
        let mut body = Map::new();
        body.insert("amount".into(), json!(2500));
        body.insert("api_key".into(), json!(SECRET));
        body.insert(
            "nested".into(),
            json!({"client_secret": SECRET, "label": "invoice"}),
        );
        body
    }

    #[test]
    fn a_cassette_never_carries_a_credential() {
        let cassette = Cassette::new(
            "stripe.charges.create",
            "POST",
            &format!("https://api.stripe.com/v1/charges?api_key={SECRET}"),
            &body_with_secret(),
            true,
            200,
            recorded_headers(&reqwest::header::HeaderMap::new()),
            &format!(r#"{{"id":"ch_1","secret":"{SECRET}"}}"#),
        );
        let encoded = serde_json::to_string(&cassette).expect("cassette serializes");
        assert!(
            !encoded.contains(SECRET),
            "credential leaked into cassette: {encoded}"
        );
    }

    #[test]
    fn userinfo_and_sensitive_query_values_are_stripped() {
        let scrubbed = scrub_url(&format!(
            "https://user:{SECRET}@api.example.com/v1/x?token={SECRET}&page=2"
        ));
        assert!(!scrubbed.contains(SECRET), "secret survived: {scrubbed}");
        assert!(
            scrubbed.contains("page=2"),
            "benign param dropped: {scrubbed}"
        );
    }

    #[test]
    fn the_key_agrees_between_a_live_url_and_an_already_scrubbed_one() {
        let live = format!("https://api.stripe.com/v1/charges?api_key={SECRET}&page=2");
        let scrubbed = scrub_url(&live);
        let body = Value::Object(body_with_secret());
        assert_eq!(
            match_key("POST", &live, &body),
            match_key("POST", &scrubbed, &body),
            "a replayer holding the live URL must find the recorded cassette"
        );
    }

    #[test]
    fn the_key_is_stable_and_varies_with_method_url_and_body() {
        let url = "https://api.example.com/v1/charges";
        let body = Value::Object(body_with_secret());
        let base = match_key("POST", url, &body);

        assert_eq!(
            base,
            match_key("post", url, &body),
            "method case must not matter"
        );
        assert_ne!(base, match_key("PUT", url, &body), "method must be keyed");
        assert_ne!(
            base,
            match_key("POST", "https://api.example.com/v1/refunds", &body),
            "path must be keyed"
        );

        let mut other = body_with_secret();
        other.insert("amount".into(), json!(9900));
        assert_ne!(
            base,
            match_key("POST", url, &Value::Object(other)),
            "body must be keyed"
        );
    }

    #[test]
    fn response_headers_are_allowlisted_not_merely_redacted() {
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert("retry-after", "30".parse().expect("header value"));
        headers.insert("set-cookie", "session=abc".parse().expect("header value"));
        let recorded = recorded_headers(&headers);
        assert_eq!(recorded.get("retry-after").map(String::as_str), Some("30"));
        assert!(
            !recorded.contains_key("set-cookie"),
            "unlisted header recorded: {recorded:?}"
        );
    }

    #[test]
    fn a_cassette_round_trips_and_lands_under_its_tool_key() {
        let cassette = Cassette::new(
            "stripe.charges.create",
            "POST",
            "https://api.stripe.com/v1/charges",
            &body_with_secret(),
            true,
            201,
            BTreeMap::new(),
            r#"{"id":"ch_1"}"#,
        );
        let encoded = serde_json::to_string(&cassette).expect("cassette serializes");
        let decoded: Cassette = serde_json::from_str(&encoded).expect("cassette deserializes");
        assert_eq!(decoded, cassette);

        let path = cassette.path_within(Path::new("/tmp/cassettes"));
        assert!(
            path.starts_with("/tmp/cassettes/stripe.charges.create"),
            "unexpected path: {path:?}"
        );
        assert_eq!(path.extension().and_then(|e| e.to_str()), Some("json"));
    }

    #[test]
    fn a_traversing_tool_key_cannot_escape_the_cassette_directory() {
        let cassette = Cassette::new(
            "../../etc/passwd",
            "GET",
            "https://api.example.com/v1/x",
            &Map::new(),
            false,
            200,
            BTreeMap::new(),
            "{}",
        );
        let path = cassette.path_within(Path::new("/tmp/cassettes"));
        assert!(
            path.starts_with("/tmp/cassettes"),
            "tool key escaped the cassette directory: {path:?}"
        );
        assert!(!path.to_string_lossy().contains(".."));
    }
}
