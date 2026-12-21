//! Web search providers behind one normalized result shape.
//!
//! Every provider returns [`SearchHit`] (`title`, `url`, `content`), and
//! [`ProviderChain`] tries the configured providers in order until one answers
//! with at least one hit. The `web_search` tool runs the chain directly and
//! records nothing. Company OS work goes through `company_web_search`, whose
//! gateway (`company_os::web_search_gateway`) runs the same chain behind a
//! per-company cache and an immutable evidence record.
//!
//! A configured `SEARXNG_URL` is exclusive: no query goes to another provider,
//! even when that service fails. With `HSM_COMPANY_OS_OFFLINE=1` it is required.
//!
//! Providers, in the default order (`HSM_WEB_SEARCH_PROVIDERS` overrides it,
//! e.g. `brave,duckduckgo`); a provider without its configuration is skipped:
//! - `searxng` — `SEARXNG_URL` (self-hosted JSON API)
//! - `brave` — `BRAVE_API_KEY`
//! - `serper` — `SERPER_API_KEY`
//! - `duckduckgo` — no key (HTML results page)

use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{anyhow, Result};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tracing::warn;

use super::{object_schema, Tool, ToolOutput};
use crate::company_os::searxng::{search_searxng, searxng_client};

/// Results returned when the caller does not ask for a count.
pub const DEFAULT_RESULT_LIMIT: usize = 6;
/// Largest result count any provider is asked for.
pub const MAX_RESULT_LIMIT: usize = 10;
/// Longest `content` kept per hit, in characters.
const MAX_CONTENT_CHARS: usize = 1_000;
/// Longest provider error kept in an attempt record, in characters.
const MAX_ERROR_CHARS: usize = 300;
const MAX_PROVIDER_BODY_BYTES: usize = 2 * 1024 * 1024;
const PROVIDER_TIMEOUT: Duration = Duration::from_secs(20);
const PROVIDER_ORDER_ENV: &str = "HSM_WEB_SEARCH_PROVIDERS";

/// One search result in the shape every provider is normalized to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchHit {
    pub title: String,
    pub url: String,
    pub content: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProviderKind {
    Searxng,
    Brave,
    Serper,
    DuckDuckGo,
}

impl ProviderKind {
    pub const DEFAULT_ORDER: [ProviderKind; 4] = [
        ProviderKind::Searxng,
        ProviderKind::Brave,
        ProviderKind::Serper,
        ProviderKind::DuckDuckGo,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            ProviderKind::Searxng => "searxng",
            ProviderKind::Brave => "brave",
            ProviderKind::Serper => "serper",
            ProviderKind::DuckDuckGo => "duckduckgo",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::DEFAULT_ORDER
            .into_iter()
            .find(|kind| kind.as_str().eq_ignore_ascii_case(name.trim()))
    }
}

/// Parse a comma-separated provider order. `None` or a blank value gives the
/// default order; an unknown name is an error rather than a silent skip.
pub fn parse_provider_order(spec: Option<&str>) -> Result<Vec<ProviderKind>, String> {
    let Some(spec) = spec.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(ProviderKind::DEFAULT_ORDER.to_vec());
    };
    let mut order = Vec::new();
    for name in spec.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        let kind = ProviderKind::parse(name).ok_or_else(|| {
            format!(
                "{PROVIDER_ORDER_ENV}: unknown provider `{name}` (expected searxng, brave, serper or duckduckgo)"
            )
        })?;
        if !order.contains(&kind) {
            order.push(kind);
        }
    }
    if order.is_empty() {
        return Err(format!("{PROVIDER_ORDER_ENV} names no provider"));
    }
    Ok(order)
}

/// The providers a query may reach. The operator's own search service is
/// exclusive, and offline mode never reaches a public one.
fn permitted_providers(
    order: Vec<ProviderKind>,
    searxng_configured: bool,
    offline: bool,
) -> Result<Vec<ProviderKind>, String> {
    if searxng_configured {
        Ok(vec![ProviderKind::Searxng])
    } else if offline {
        Err("offline mode requires a configured SEARXNG_URL".to_string())
    } else {
        Ok(order)
    }
}

#[async_trait::async_trait]
pub trait SearchProvider: Send + Sync {
    fn name(&self) -> &'static str;
    async fn search(&self, query: &str, limit: usize) -> Result<Vec<SearchHit>>;
}

/// What one provider did for one chain search.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProviderAttempt {
    pub provider: String,
    pub ok: bool,
    pub hits: usize,
    pub latency_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// The first provider that answered, its hits, and every attempt in order.
#[derive(Clone, Debug)]
pub struct ChainAnswer {
    pub provider: &'static str,
    pub hits: Vec<SearchHit>,
    pub attempts: Vec<ProviderAttempt>,
}

/// No provider returned a hit. `attempts` is empty when none is configured.
#[derive(Clone, Debug)]
pub struct ChainExhausted {
    pub attempts: Vec<ProviderAttempt>,
}

impl std::fmt::Display for ChainExhausted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.attempts.is_empty() {
            return write!(f, "no web search provider is configured");
        }
        let reasons = self
            .attempts
            .iter()
            .map(|a| {
                format!(
                    "{}: {}",
                    a.provider,
                    a.error.as_deref().unwrap_or("no result")
                )
            })
            .collect::<Vec<_>>()
            .join("; ");
        write!(f, "no web search provider answered ({reasons})")
    }
}

/// Configured providers in the order they are tried.
pub struct ProviderChain {
    providers: Vec<Arc<dyn SearchProvider>>,
}

impl ProviderChain {
    pub fn new(providers: Vec<Arc<dyn SearchProvider>>) -> Self {
        Self { providers }
    }

    /// Build the chain from the environment (see the module docs).
    pub fn from_env() -> Result<Self, String> {
        let order = parse_provider_order(std::env::var(PROVIDER_ORDER_ENV).ok().as_deref())?;
        let explicit = std::env::var(PROVIDER_ORDER_ENV)
            .ok()
            .is_some_and(|s| !s.trim().is_empty());
        let order = permitted_providers(
            order,
            env_value("SEARXNG_URL").is_some(),
            env_value("HSM_COMPANY_OS_OFFLINE").as_deref() == Some("1"),
        )?;
        let mut providers: Vec<Arc<dyn SearchProvider>> = Vec::new();
        for kind in order {
            match provider_from_env(kind)? {
                Some(provider) => providers.push(provider),
                None if explicit => warn!(
                    provider = kind.as_str(),
                    "{PROVIDER_ORDER_ENV} names a provider whose configuration is missing; skipped"
                ),
                None => {}
            }
        }
        Ok(Self::new(providers))
    }

    pub fn provider_names(&self) -> Vec<&'static str> {
        self.providers.iter().map(|p| p.name()).collect()
    }

    /// Try each provider in order. A provider that fails or returns no hit is
    /// recorded and the next one is tried.
    pub async fn search(&self, query: &str, limit: usize) -> Result<ChainAnswer, ChainExhausted> {
        let limit = limit.clamp(1, MAX_RESULT_LIMIT);
        let mut attempts = Vec::new();
        for provider in &self.providers {
            let started = Instant::now();
            let outcome = provider.search(query, limit).await;
            let latency_ms = started.elapsed().as_millis() as u64;
            match outcome {
                Ok(hits) if !hits.is_empty() => {
                    let hits = dedupe_and_limit(hits, limit);
                    attempts.push(ProviderAttempt {
                        provider: provider.name().to_string(),
                        ok: true,
                        hits: hits.len(),
                        latency_ms,
                        error: None,
                    });
                    return Ok(ChainAnswer {
                        provider: provider.name(),
                        hits,
                        attempts,
                    });
                }
                Ok(_) => attempts.push(ProviderAttempt {
                    provider: provider.name().to_string(),
                    ok: false,
                    hits: 0,
                    latency_ms,
                    error: Some("no result".to_string()),
                }),
                Err(error) => attempts.push(ProviderAttempt {
                    provider: provider.name().to_string(),
                    ok: false,
                    hits: 0,
                    latency_ms,
                    error: Some(error.to_string().chars().take(MAX_ERROR_CHARS).collect()),
                }),
            }
        }
        Err(ChainExhausted { attempts })
    }
}

fn shared_client() -> Client {
    static CLIENT: OnceLock<Client> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            Client::builder()
                .timeout(PROVIDER_TIMEOUT)
                .user_agent("HSM-II/0.1.0 (Research Agent)")
                .build()
                .unwrap_or_else(|e| {
                    warn!("web search client builder failed, using the default client: {e}");
                    Client::new()
                })
        })
        .clone()
}

fn env_value(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

fn provider_from_env(kind: ProviderKind) -> Result<Option<Arc<dyn SearchProvider>>, String> {
    let provider: Option<Arc<dyn SearchProvider>> = match kind {
        ProviderKind::Searxng => match env_value("SEARXNG_URL") {
            Some(base_url) => Some(Arc::new(SearxngProvider {
                client: searxng_client().map_err(|error| format!("SearXNG client: {error}"))?,
                base_url,
            })),
            None => None,
        },
        ProviderKind::Brave => match env_value("BRAVE_API_KEY") {
            Some(api_key) => Some(Arc::new(BraveProvider {
                client: shared_client(),
                api_key,
            })),
            None => None,
        },
        ProviderKind::Serper => match env_value("SERPER_API_KEY") {
            Some(api_key) => Some(Arc::new(SerperProvider {
                client: shared_client(),
                api_key,
            })),
            None => None,
        },
        ProviderKind::DuckDuckGo => Some(Arc::new(DuckDuckGoProvider {
            client: shared_client(),
        })),
    };
    Ok(provider)
}

/// Trim fields, default an empty title to the URL, cap `content`, and drop a
/// hit without a URL.
fn normalize_hit(title: &str, url: &str, content: &str) -> Option<SearchHit> {
    let url = url.trim();
    if url.is_empty() {
        return None;
    }
    let title = match title.trim() {
        "" => url,
        title => title,
    };
    Some(SearchHit {
        title: title.to_string(),
        url: url.to_string(),
        content: content.trim().chars().take(MAX_CONTENT_CHARS).collect(),
    })
}

fn dedupe_and_limit(hits: Vec<SearchHit>, limit: usize) -> Vec<SearchHit> {
    let mut seen = std::collections::HashSet::new();
    hits.into_iter()
        .filter(|hit| seen.insert(hit.url.clone()))
        .take(limit)
        .collect()
}

fn str_field<'a>(item: &'a Value, key: &str) -> &'a str {
    item.get(key).and_then(Value::as_str).unwrap_or("")
}

/// Hits from a Brave Web Search API response (`web.results[]`).
pub fn hits_from_brave(body: &Value) -> Vec<SearchHit> {
    body.pointer("/web/results")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|r| {
            normalize_hit(
                str_field(r, "title"),
                str_field(r, "url"),
                str_field(r, "description"),
            )
        })
        .collect()
}

/// Hits from a Serper response (`organic[]`).
pub fn hits_from_serper(body: &Value) -> Vec<SearchHit> {
    body.get("organic")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|r| {
            normalize_hit(
                str_field(r, "title"),
                str_field(r, "link"),
                str_field(r, "snippet"),
            )
        })
        .collect()
}

/// Hits parsed from a DuckDuckGo HTML results page.
pub fn hits_from_duckduckgo_html(html: &str) -> Vec<SearchHit> {
    static TITLE: OnceLock<regex::Regex> = OnceLock::new();
    static SNIPPET: OnceLock<regex::Regex> = OnceLock::new();
    let title_re = TITLE.get_or_init(|| {
        regex::Regex::new(r#"<a[^>]*class="result__a"[^>]*href="([^"]+)"[^>]*>([^<]+)</a>"#)
            .expect("static DuckDuckGo title pattern")
    });
    let snippet_re = SNIPPET.get_or_init(|| {
        regex::Regex::new(r#"<a[^>]*class="result__snippet"[^>]*>([^<]+)</a>"#)
            .expect("static DuckDuckGo snippet pattern")
    });
    let snippets: Vec<&str> = snippet_re
        .captures_iter(html)
        .filter_map(|cap| cap.get(1).map(|m| m.as_str()))
        .collect();
    title_re
        .captures_iter(html)
        .enumerate()
        .filter_map(|(i, cap)| {
            normalize_hit(
                cap.get(2)?.as_str(),
                cap.get(1)?.as_str(),
                snippets.get(i).copied().unwrap_or(""),
            )
        })
        .collect()
}

async fn read_provider_body(response: reqwest::Response, provider: &str) -> Result<String> {
    let status = response.status();
    let body = response.bytes().await?;
    if body.len() > MAX_PROVIDER_BODY_BYTES {
        return Err(anyhow!(
            "{provider} response exceeded {MAX_PROVIDER_BODY_BYTES} bytes"
        ));
    }
    if !status.is_success() {
        return Err(anyhow!("{provider} HTTP {}", status.as_u16()));
    }
    Ok(String::from_utf8_lossy(&body).into_owned())
}

struct SearxngProvider {
    client: Client,
    base_url: String,
}

#[async_trait::async_trait]
impl SearchProvider for SearxngProvider {
    fn name(&self) -> &'static str {
        ProviderKind::Searxng.as_str()
    }

    async fn search(&self, query: &str, limit: usize) -> Result<Vec<SearchHit>> {
        let report = search_searxng(
            &self.client,
            &self.base_url,
            query,
            "general",
            1,
            limit,
            None,
            None,
            None,
        )
        .await?;
        Ok(report
            .results
            .iter()
            .filter_map(|r| normalize_hit(&r.title, &r.url, &r.snippet))
            .collect())
    }
}

struct BraveProvider {
    client: Client,
    api_key: String,
}

#[async_trait::async_trait]
impl SearchProvider for BraveProvider {
    fn name(&self) -> &'static str {
        ProviderKind::Brave.as_str()
    }

    async fn search(&self, query: &str, limit: usize) -> Result<Vec<SearchHit>> {
        let response = self
            .client
            .get("https://api.search.brave.com/res/v1/web/search")
            .header("X-Subscription-Token", &self.api_key)
            .query(&[("q", query), ("count", &limit.to_string())])
            .send()
            .await?;
        let body = read_provider_body(response, "brave").await?;
        Ok(hits_from_brave(&serde_json::from_str(&body)?))
    }
}

struct SerperProvider {
    client: Client,
    api_key: String,
}

#[async_trait::async_trait]
impl SearchProvider for SerperProvider {
    fn name(&self) -> &'static str {
        ProviderKind::Serper.as_str()
    }

    async fn search(&self, query: &str, limit: usize) -> Result<Vec<SearchHit>> {
        let response = self
            .client
            .post("https://google.serper.dev/search")
            .header("X-API-KEY", &self.api_key)
            .json(&json!({ "q": query, "num": limit }))
            .send()
            .await?;
        let body = read_provider_body(response, "serper").await?;
        Ok(hits_from_serper(&serde_json::from_str(&body)?))
    }
}

struct DuckDuckGoProvider {
    client: Client,
}

#[async_trait::async_trait]
impl SearchProvider for DuckDuckGoProvider {
    fn name(&self) -> &'static str {
        ProviderKind::DuckDuckGo.as_str()
    }

    async fn search(&self, query: &str, limit: usize) -> Result<Vec<SearchHit>> {
        let response = self
            .client
            .get("https://duckduckgo.com/html/")
            .query(&[("q", query)])
            .send()
            .await?;
        let html = read_provider_body(response, "duckduckgo").await?;
        let mut hits = hits_from_duckduckgo_html(&html);
        hits.truncate(limit);
        Ok(hits)
    }
}

/// Numbered text rendering of hits, shared by both search tools.
pub fn format_hits(hits: &[SearchHit]) -> String {
    let mut out = String::new();
    for (i, hit) in hits.iter().enumerate() {
        out.push_str(&format!("{}. {}\n   URL: {}\n", i + 1, hit.title, hit.url));
        if !hit.content.is_empty() {
            out.push_str(&format!("   {}\n", hit.content));
        }
        out.push('\n');
    }
    out
}

/// Read a result count from tool params, defaulting and clamping it.
pub fn result_limit_param(params: &Value, keys: &[&str]) -> usize {
    keys.iter()
        .find_map(|key| params.get(*key).and_then(Value::as_u64))
        .map(|n| n as usize)
        .unwrap_or(DEFAULT_RESULT_LIMIT)
        .clamp(1, MAX_RESULT_LIMIT)
}

/// Unrecorded web search over the provider chain.
pub struct WebSearchTool {
    chain: Result<ProviderChain, String>,
}

impl WebSearchTool {
    pub fn new() -> Self {
        Self {
            chain: ProviderChain::from_env(),
        }
    }
}

impl Default for WebSearchTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl Tool for WebSearchTool {
    fn name(&self) -> &str {
        "web_search"
    }

    fn description(&self) -> &str {
        "Search the web. Uses the operator's SearXNG service alone when one is configured, \
         otherwise tries Brave, Serper and DuckDuckGo in order. Returns titles, URLs and content snippets from the first that answers. \
         Nothing is cached or recorded; for Company OS work use company_web_search."
    }

    fn parameters_schema(&self) -> Value {
        object_schema(vec![
            ("query", "The search query", true),
            (
                "num_results",
                "Number of results to return (1-10, default 6)",
                false,
            ),
        ])
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let query = params
            .get("query")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        if query.is_empty() {
            return ToolOutput::error("Query parameter is required");
        }
        let chain = match &self.chain {
            Ok(chain) => chain,
            Err(error) => return ToolOutput::error(format!("web_search: {error}")),
        };
        let limit = result_limit_param(&params, &["num_results"]);
        match chain.search(query, limit).await {
            Ok(answer) => ToolOutput::success(format!(
                "Found {} results via {}:\n\n{}",
                answer.hits.len(),
                answer.provider,
                format_hits(&answer.hits)
            ))
            .with_metadata(json!({
                "provider": answer.provider,
                "result_count": answer.hits.len(),
                "attempts": answer.attempts,
            })),
            Err(exhausted) => ToolOutput::error(format!("Search failed: {exhausted}"))
                .with_metadata(json!({ "attempts": exhausted.attempts })),
        }
    }
}

/// Scripted providers for chain and gateway tests.
#[cfg(test)]
pub(crate) mod testing {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    pub(crate) struct FakeProvider {
        name: &'static str,
        answer: std::result::Result<Vec<SearchHit>, String>,
        calls: AtomicUsize,
    }

    impl FakeProvider {
        pub(crate) fn new(
            name: &'static str,
            answer: std::result::Result<Vec<SearchHit>, String>,
        ) -> Arc<Self> {
            Arc::new(Self {
                name,
                answer,
                calls: AtomicUsize::new(0),
            })
        }

        pub(crate) fn calls(&self) -> usize {
            self.calls.load(Ordering::SeqCst)
        }
    }

    #[async_trait::async_trait]
    impl SearchProvider for FakeProvider {
        fn name(&self) -> &'static str {
            self.name
        }

        async fn search(&self, _query: &str, _limit: usize) -> Result<Vec<SearchHit>> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.answer.clone().map_err(|e| anyhow!(e))
        }
    }

    pub(crate) fn hit(n: usize) -> SearchHit {
        SearchHit {
            title: format!("Title {n}"),
            url: format!("https://example.com/{n}"),
            content: format!("content {n}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::{hit, FakeProvider};
    use super::*;

    #[tokio::test]
    async fn chain_falls_through_failing_and_empty_providers_to_the_first_answer() {
        let down = FakeProvider::new("down", Err("HTTP 503".into()));
        let empty = FakeProvider::new("empty", Ok(vec![]));
        let good = FakeProvider::new("good", Ok(vec![hit(1), hit(2)]));
        let unused = FakeProvider::new("unused", Ok(vec![hit(9)]));
        let chain = ProviderChain::new(vec![
            down.clone(),
            empty.clone(),
            good.clone(),
            unused.clone(),
        ]);

        let answer = chain.search("q", 6).await.expect("third provider answers");

        assert_eq!(answer.provider, "good");
        assert_eq!(answer.hits, vec![hit(1), hit(2)]);
        let tried: Vec<(&str, bool)> = answer
            .attempts
            .iter()
            .map(|a| (a.provider.as_str(), a.ok))
            .collect();
        assert_eq!(
            tried,
            vec![("down", false), ("empty", false), ("good", true)]
        );
        assert_eq!(answer.attempts[0].error.as_deref(), Some("HTTP 503"));
        assert_eq!(
            unused.calls(),
            0,
            "a provider after the answering one must not be called"
        );
    }

    #[tokio::test]
    async fn exhausted_chain_reports_every_attempt_and_an_empty_chain_says_unconfigured() {
        let chain = ProviderChain::new(vec![
            FakeProvider::new("a", Err("timeout".into())),
            FakeProvider::new("b", Ok(vec![])),
        ]);
        let exhausted = chain.search("q", 6).await.expect_err("nobody answers");
        assert_eq!(exhausted.attempts.len(), 2);
        assert_eq!(
            exhausted.to_string(),
            "no web search provider answered (a: timeout; b: no result)"
        );

        let none = ProviderChain::new(vec![])
            .search("q", 6)
            .await
            .expect_err("no provider");
        assert_eq!(none.to_string(), "no web search provider is configured");
    }

    #[tokio::test]
    async fn chain_dedupes_urls_and_caps_the_result_count() {
        let mut hits: Vec<SearchHit> = (0..12).map(hit).collect();
        hits.insert(1, hit(0));
        let chain = ProviderChain::new(vec![FakeProvider::new("p", Ok(hits))]);
        let answer = chain.search("q", 4).await.expect("answer");
        let urls: Vec<&str> = answer.hits.iter().map(|h| h.url.as_str()).collect();
        assert_eq!(
            urls,
            vec![
                "https://example.com/0",
                "https://example.com/1",
                "https://example.com/2",
                "https://example.com/3"
            ]
        );
    }

    #[test]
    fn provider_order_defaults_dedupes_and_rejects_unknown_names() {
        assert_eq!(
            parse_provider_order(None).unwrap(),
            ProviderKind::DEFAULT_ORDER.to_vec()
        );
        assert_eq!(
            parse_provider_order(Some("  ")).unwrap(),
            ProviderKind::DEFAULT_ORDER.to_vec()
        );
        assert_eq!(
            parse_provider_order(Some("Brave, duckduckgo,brave")).unwrap(),
            vec![ProviderKind::Brave, ProviderKind::DuckDuckGo]
        );
        let error = parse_provider_order(Some("brave,bing")).unwrap_err();
        assert!(error.contains("unknown provider `bing`"), "{error}");
    }

    #[test]
    fn a_configured_search_service_is_exclusive_and_offline_mode_requires_it() {
        let order = || vec![ProviderKind::Brave, ProviderKind::DuckDuckGo];
        for offline in [false, true] {
            assert_eq!(
                permitted_providers(order(), true, offline).unwrap(),
                vec![ProviderKind::Searxng],
                "no query may leave the operator's service (offline: {offline})"
            );
        }
        let refusal = permitted_providers(order(), false, true).unwrap_err();
        assert!(refusal.contains("SEARXNG_URL"), "{refusal}");
        assert_eq!(permitted_providers(order(), false, false).unwrap(), order());
    }

    #[test]
    fn brave_and_serper_responses_normalize_to_title_url_content() {
        let brave = json!({"web": {"results": [
            {"title": " Rust ", "url": "https://rust-lang.org", "description": "A language"},
            {"title": "", "url": "https://untitled.example", "description": ""},
            {"title": "No URL", "url": "  ", "description": "dropped"}
        ]}});
        assert_eq!(
            hits_from_brave(&brave),
            vec![
                SearchHit {
                    title: "Rust".into(),
                    url: "https://rust-lang.org".into(),
                    content: "A language".into()
                },
                SearchHit {
                    title: "https://untitled.example".into(),
                    url: "https://untitled.example".into(),
                    content: String::new()
                },
            ]
        );

        let serper = json!({"organic": [
            {"title": "Docs", "link": "https://docs.rs", "snippet": "x".repeat(MAX_CONTENT_CHARS + 50)}
        ]});
        let hits = hits_from_serper(&serper);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].url, "https://docs.rs");
        assert_eq!(hits[0].content.chars().count(), MAX_CONTENT_CHARS);
        assert!(hits_from_serper(&json!({"error": "quota"})).is_empty());
    }

    #[test]
    fn duckduckgo_html_pairs_titles_with_snippets() {
        let html = r#"
            <a rel="nofollow" class="result__a" href="https://a.example">Alpha</a>
            <a class="result__snippet" href="https://a.example">First snippet</a>
            <a rel="nofollow" class="result__a" href="https://b.example">Beta</a>
        "#;
        let hits = hits_from_duckduckgo_html(html);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].title, "Alpha");
        assert_eq!(hits[0].content, "First snippet");
        assert_eq!(hits[1].url, "https://b.example");
        assert_eq!(hits[1].content, "");
    }

    #[test]
    fn result_limit_defaults_to_six_and_clamps() {
        assert_eq!(result_limit_param(&json!({}), &["limit"]), 6);
        assert_eq!(result_limit_param(&json!({"limit": 0}), &["limit"]), 1);
        assert_eq!(result_limit_param(&json!({"limit": 50}), &["limit"]), 10);
        assert_eq!(
            result_limit_param(&json!({"num_results": 3}), &["limit", "num_results"]),
            3
        );
    }
}
