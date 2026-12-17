//! Company OS web search gateway: one shared search surface for every agent.
//!
//! `POST /api/company/companies/:company_id/web-search` runs a query through the
//! provider chain (`tools::web_search::ProviderChain`) behind two company-scoped
//! tables:
//! - an exact cache keyed by (normalized query, limit, freshness). `news`
//!   entries expire after `HSM_WEB_SEARCH_TTL_NEWS_SECS` (default 1 hour),
//!   `stable` ones after `HSM_WEB_SEARCH_TTL_STABLE_SECS` (default 7 days);
//! - an immutable evidence row per distinct result set, addressed by the
//!   SHA-256 of (normalized query, provider, hits) and referenced as
//!   `web_search_evidence:<id>` from receipts and decision episodes.
//!
//! Every served search, cache hit or not, writes one `web_search_served`
//! governance receipt carrying the provider, cache status, provider calls,
//! latency and cost. Cost is known only for providers whose per-call price is
//! set in `HSM_WEB_SEARCH_PRICE_USD_<PROVIDER>` (e.g. `..._BRAVE=0.005`); it
//! prices the answering call and leaves failed attempts unpriced.
//!
//! `GET …/web-search/evidence/:evidence_id` reads one evidence row back.
//!
//! The provider call happens between two transactions, never inside one: the
//! first revalidates authority and reads the cache, the second revalidates
//! again and writes evidence, cache and receipt together.

use axum::{
    extract::{Extension, Path, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::types::Json as SqlxJson;
use std::time::Instant;
use uuid::Uuid;

use crate::console::ConsoleState;
use crate::tools::web_search::{
    ProviderAttempt, ProviderChain, SearchHit, DEFAULT_RESULT_LIMIT, MAX_RESULT_LIMIT,
};

use super::http_api::VerifiedMutationAdmission;
use super::work_package_governance::SCOPE_TOOLS;
use super::{db_err, no_db};

type ApiError = (StatusCode, Json<Value>);

pub const RESULT_SCHEMA: &str = "company_os.web_search_result.v1";
pub const EVIDENCE_SCHEMA: &str = "company_os.web_search_evidence.v1";
pub const EVIDENCE_REF_KIND: &str = "web_search_evidence";
const RECEIPT_ACTION: &str = "web_search_served";
const MAX_QUERY_CHARS: usize = 500;
const DEFAULT_NEWS_TTL_SECS: i64 = 3_600;
const DEFAULT_STABLE_TTL_SECS: i64 = 7 * 24 * 3_600;

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/web-search",
            post(post_web_search),
        )
        .route(
            "/api/company/companies/:company_id/web-search/evidence/:evidence_id",
            get(get_web_search_evidence),
        )
}

/// How long a cached answer may be served: `news` for anything that changes
/// (the default), `stable` for facts that do not.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Freshness {
    #[default]
    News,
    Stable,
}

impl Freshness {
    pub fn as_str(self) -> &'static str {
        match self {
            Freshness::News => "news",
            Freshness::Stable => "stable",
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WebSearchRequest {
    pub query: String,
    #[serde(default)]
    pub limit: Option<usize>,
    #[serde(default)]
    pub freshness: Freshness,
    /// Skip the cache read; the fresh answer still replaces the cache entry.
    #[serde(default)]
    pub fresh: bool,
}

/// A validated request with its derived cache key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedSearch {
    pub query: String,
    pub limit: usize,
    pub freshness: Freshness,
    pub fresh: bool,
    pub cache_key: String,
}

/// Collapse whitespace and lowercase, so trivially different spellings of one
/// question share a cache entry and an evidence id.
pub fn normalize_query(query: &str) -> String {
    query
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub fn cache_key(normalized_query: &str, limit: usize, freshness: Freshness) -> String {
    sha256_hex(format!("v1\n{normalized_query}\n{limit}\n{}", freshness.as_str()).as_bytes())
}

/// Content address of a result set: the same query, provider and hits always
/// give the same id.
pub fn evidence_id(normalized_query: &str, provider: &str, hits: &[SearchHit]) -> String {
    let canonical =
        json!({ "v": 1, "query": normalized_query, "provider": provider, "hits": hits });
    sha256_hex(canonical.to_string().as_bytes())
}

pub fn prepare(request: WebSearchRequest) -> Result<PreparedSearch, String> {
    let query = normalize_query(&request.query);
    if query.is_empty() {
        return Err("query is required".into());
    }
    if query.chars().count() > MAX_QUERY_CHARS {
        return Err(format!("query exceeds {MAX_QUERY_CHARS} characters"));
    }
    let limit = request
        .limit
        .unwrap_or(DEFAULT_RESULT_LIMIT)
        .clamp(1, MAX_RESULT_LIMIT);
    let cache_key = cache_key(&query, limit, request.freshness);
    Ok(PreparedSearch {
        query,
        limit,
        freshness: request.freshness,
        fresh: request.fresh,
        cache_key,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TtlPolicy {
    pub news_secs: i64,
    pub stable_secs: i64,
}

impl Default for TtlPolicy {
    fn default() -> Self {
        Self {
            news_secs: DEFAULT_NEWS_TTL_SECS,
            stable_secs: DEFAULT_STABLE_TTL_SECS,
        }
    }
}

fn positive_secs(raw: Option<String>, default: i64) -> i64 {
    raw.and_then(|v| v.trim().parse::<i64>().ok())
        .filter(|v| *v > 0)
        .unwrap_or(default)
}

impl TtlPolicy {
    pub fn from_env() -> Self {
        Self {
            news_secs: positive_secs(
                std::env::var("HSM_WEB_SEARCH_TTL_NEWS_SECS").ok(),
                DEFAULT_NEWS_TTL_SECS,
            ),
            stable_secs: positive_secs(
                std::env::var("HSM_WEB_SEARCH_TTL_STABLE_SECS").ok(),
                DEFAULT_STABLE_TTL_SECS,
            ),
        }
    }

    pub fn seconds(&self, freshness: Freshness) -> i64 {
        match freshness {
            Freshness::News => self.news_secs,
            Freshness::Stable => self.stable_secs,
        }
    }
}

/// Per-call provider price in USD from `HSM_WEB_SEARCH_PRICE_USD_<PROVIDER>`.
pub fn provider_price_usd(provider: &str) -> Option<f64> {
    std::env::var(format!(
        "HSM_WEB_SEARCH_PRICE_USD_{}",
        provider.to_ascii_uppercase()
    ))
    .ok()
    .and_then(|v| v.trim().parse::<f64>().ok())
    .filter(|p| p.is_finite() && *p >= 0.0)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CacheStatus {
    Hit,
    Miss,
    Bypass,
}

#[derive(Clone, Debug, Serialize)]
pub struct RankedHit {
    pub rank: usize,
    #[serde(flatten)]
    pub hit: SearchHit,
}

fn ranked(hits: Vec<SearchHit>) -> Vec<RankedHit> {
    hits.into_iter()
        .enumerate()
        .map(|(i, hit)| RankedHit { rank: i + 1, hit })
        .collect()
}

fn evidence_ref(id: &str) -> String {
    format!("{EVIDENCE_REF_KIND}:{id}")
}

#[derive(sqlx::FromRow)]
struct CachedEvidence {
    id: String,
    provider: String,
    hits: SqlxJson<Vec<SearchHit>>,
    first_retrieved_at: DateTime<Utc>,
    expires_at: DateTime<Utc>,
}

async fn cached_evidence_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    cache_key: &str,
) -> Result<Option<CachedEvidence>, sqlx::Error> {
    sqlx::query_as::<_, CachedEvidence>(
        r#"SELECT e.id, e.provider, e.hits, e.first_retrieved_at, c.expires_at
           FROM company_web_search_cache c
           JOIN company_web_search_evidence e
             ON e.company_id = c.company_id AND e.id = c.evidence_id
           WHERE c.company_id = $1 AND c.cache_key = $2 AND c.expires_at > now()"#,
    )
    .bind(company_id)
    .bind(cache_key)
    .fetch_optional(&mut **tx)
    .await
}

/// Insert the evidence row unless this exact result set is already recorded;
/// returns when the company first received it.
async fn store_evidence_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    id: &str,
    query: &str,
    provider: &str,
    hits: &[SearchHit],
) -> Result<DateTime<Utc>, sqlx::Error> {
    sqlx::query_scalar(
        r#"WITH inserted AS (
               INSERT INTO company_web_search_evidence (company_id, id, query, provider, hits)
               VALUES ($1, $2, $3, $4, $5)
               ON CONFLICT (company_id, id) DO NOTHING
               RETURNING first_retrieved_at)
           SELECT first_retrieved_at FROM inserted
           UNION ALL
           SELECT first_retrieved_at FROM company_web_search_evidence
            WHERE company_id = $1 AND id = $2
           LIMIT 1"#,
    )
    .bind(company_id)
    .bind(id)
    .bind(query)
    .bind(provider)
    .bind(SqlxJson(hits))
    .fetch_one(&mut **tx)
    .await
}

async fn upsert_cache_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    cache_key: &str,
    evidence_id: &str,
    freshness: Freshness,
    ttl_secs: i64,
) -> Result<DateTime<Utc>, sqlx::Error> {
    sqlx::query_scalar(
        r#"INSERT INTO company_web_search_cache
               (company_id, cache_key, evidence_id, freshness, expires_at)
           VALUES ($1, $2, $3, $4, now() + make_interval(secs => $5))
           ON CONFLICT (company_id, cache_key) DO UPDATE SET
               evidence_id = EXCLUDED.evidence_id,
               expires_at = EXCLUDED.expires_at,
               updated_at = now()
           RETURNING expires_at"#,
    )
    .bind(company_id)
    .bind(cache_key)
    .bind(evidence_id)
    .bind(freshness.as_str())
    .bind(ttl_secs as f64)
    .fetch_one(&mut **tx)
    .await
}

/// What one served search reports, before it is wrapped in the response.
struct Served {
    evidence_id: String,
    provider: String,
    hits: Vec<SearchHit>,
    first_retrieved_at: DateTime<Utc>,
    expires_at: DateTime<Utc>,
    cache: CacheStatus,
    attempts: Vec<ProviderAttempt>,
    cost_usd: Option<f64>,
}

#[allow(clippy::too_many_arguments)]
async fn record_served_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    actor: &str,
    governance: &Value,
    search: &PreparedSearch,
    served: &Served,
    latency_ms: u64,
) -> Result<Uuid, ApiError> {
    super::tool_catalog::record_governed_receipt_returning_id_tx(
        tx,
        company_id,
        actor,
        RECEIPT_ACTION,
        EVIDENCE_REF_KIND,
        &served.evidence_id,
        json!({
            "cache_key": search.cache_key,
            "cache_status": served.cache,
            "freshness": search.freshness,
            "limit": search.limit,
            "provider": served.provider,
            "provider_calls": served.attempts.len(),
            "hit_count": served.hits.len(),
            "cost_usd": served.cost_usd,
            "latency_ms": latency_ms,
            "attempts": served.attempts,
        }),
        governance,
    )
    .await
}

fn result_body(
    search: &PreparedSearch,
    served: Served,
    latency_ms: u64,
    receipt_id: Uuid,
) -> Value {
    let provider_calls = served.attempts.len();
    json!({
        "schema": RESULT_SCHEMA,
        "evidence_ref": evidence_ref(&served.evidence_id),
        "evidence_id": served.evidence_id,
        "receipt_id": receipt_id,
        "query": search.query,
        "freshness": search.freshness,
        "limit": search.limit,
        "provider": served.provider,
        "first_retrieved_at": served.first_retrieved_at,
        "cache": { "status": served.cache, "expires_at": served.expires_at },
        "provider_calls": provider_calls,
        "cost_usd": served.cost_usd,
        "latency_ms": latency_ms,
        "attempts": served.attempts,
        "hits": ranked(served.hits),
    })
}

#[cfg(test)]
tokio::task_local! {
    /// Scripted providers for one test's handler calls.
    static TEST_PROVIDER_CHAIN: std::sync::Arc<ProviderChain>;
}

fn provider_chain() -> Result<std::sync::Arc<ProviderChain>, String> {
    #[cfg(test)]
    if let Ok(chain) = TEST_PROVIDER_CHAIN.try_with(Clone::clone) {
        return Ok(chain);
    }
    ProviderChain::from_env().map(std::sync::Arc::new)
}

/// Serve one search: authority and cache read, the provider chain on a miss
/// (outside any transaction), then evidence, cache and receipt in a second
/// transaction that revalidates authority again.
async fn post_web_search(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(request): Json<WebSearchRequest>,
) -> Result<Json<Value>, ApiError> {
    admission.require_company(company_id)?;
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    let search = prepare(request).map_err(|error| {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": error, "schema": RESULT_SCHEMA })),
        )
    })?;
    let chain = provider_chain().map_err(|error| {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "error": error, "schema": RESULT_SCHEMA })),
        )
    })?;
    let started = Instant::now();

    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| db_err("web search admission", error))?;
    super::http_api::lock_mutation_authority_tx(&mut tx, company_id, SCOPE_TOOLS).await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        SCOPE_TOOLS,
    )
    .await?;
    if !search.fresh {
        let cached = cached_evidence_tx(&mut tx, company_id, &search.cache_key)
            .await
            .map_err(|error| db_err("web search cache read", error))?;
        if let Some(cached) = cached {
            let served = Served {
                evidence_id: cached.id,
                provider: cached.provider,
                hits: cached.hits.0,
                first_retrieved_at: cached.first_retrieved_at,
                expires_at: cached.expires_at,
                cache: CacheStatus::Hit,
                attempts: Vec::new(),
                cost_usd: Some(0.0),
            };
            let latency_ms = started.elapsed().as_millis() as u64;
            let receipt_id = record_served_tx(
                &mut tx,
                company_id,
                &actor,
                &governance,
                &search,
                &served,
                latency_ms,
            )
            .await?;
            tx.commit()
                .await
                .map_err(|error| db_err("commit web search cache hit", error))?;
            return Ok(Json(result_body(&search, served, latency_ms, receipt_id)));
        }
    }
    // Nothing is written before the provider call; release the connection
    // instead of holding the authority lock across network I/O.
    tx.commit()
        .await
        .map_err(|error| db_err("commit web search admission", error))?;

    let answer = chain
        .search(&search.query, search.limit)
        .await
        .map_err(|exhausted| {
            (
                StatusCode::BAD_GATEWAY,
                Json(json!({
                    "error": exhausted.to_string(),
                    "schema": RESULT_SCHEMA,
                    "attempts": exhausted.attempts,
                })),
            )
        })?;
    let evidence_id = evidence_id(&search.query, answer.provider, &answer.hits);

    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| db_err("web search write", error))?;
    super::http_api::lock_mutation_authority_tx(&mut tx, company_id, SCOPE_TOOLS).await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        SCOPE_TOOLS,
    )
    .await?;
    let first_retrieved_at = store_evidence_tx(
        &mut tx,
        company_id,
        &evidence_id,
        &search.query,
        answer.provider,
        &answer.hits,
    )
    .await
    .map_err(|error| db_err("web search evidence", error))?;
    let expires_at = upsert_cache_tx(
        &mut tx,
        company_id,
        &search.cache_key,
        &evidence_id,
        search.freshness,
        TtlPolicy::from_env().seconds(search.freshness),
    )
    .await
    .map_err(|error| db_err("web search cache write", error))?;
    let served = Served {
        evidence_id,
        provider: answer.provider.to_string(),
        hits: answer.hits,
        first_retrieved_at,
        expires_at,
        cache: if search.fresh {
            CacheStatus::Bypass
        } else {
            CacheStatus::Miss
        },
        attempts: answer.attempts,
        cost_usd: provider_price_usd(answer.provider),
    };
    let latency_ms = started.elapsed().as_millis() as u64;
    let receipt_id = record_served_tx(
        &mut tx,
        company_id,
        &actor,
        &governance,
        &search,
        &served,
        latency_ms,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| db_err("commit web search", error))?;
    Ok(Json(result_body(&search, served, latency_ms, receipt_id)))
}

fn is_evidence_id(id: &str) -> bool {
    id.len() == 64 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

#[derive(sqlx::FromRow)]
struct EvidenceRow {
    query: String,
    provider: String,
    hits: SqlxJson<Vec<SearchHit>>,
    first_retrieved_at: DateTime<Utc>,
}

async fn get_web_search_evidence(
    State(st): State<ConsoleState>,
    Path((company_id, evidence_id)): Path<(Uuid, String)>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let Some(ref pool) = st.company_db_read_only else {
        return Err(no_db());
    };
    if !is_evidence_id(&evidence_id) {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "evidence_id must be 64 lowercase hex characters" })),
        ));
    }
    let mut tx = company_os_core::database::begin_read_only_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| db_err("web search evidence read", error))?;
    super::tool_catalog::require_governed_principal_read_only_tx(
        &mut tx,
        company_id,
        &headers,
        SCOPE_TOOLS,
    )
    .await?;
    let row = sqlx::query_as::<_, EvidenceRow>(
        r#"SELECT query, provider, hits, first_retrieved_at
           FROM company_web_search_evidence WHERE company_id = $1 AND id = $2"#,
    )
    .bind(company_id)
    .bind(&evidence_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| db_err("web search evidence read", error))?;
    tx.commit()
        .await
        .map_err(|error| db_err("commit web search evidence read", error))?;
    let Some(row) = row else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "web search evidence not found" })),
        ));
    };
    Ok(Json(json!({
        "schema": EVIDENCE_SCHEMA,
        "evidence_ref": evidence_ref(&evidence_id),
        "evidence_id": evidence_id,
        "query": row.query,
        "provider": row.provider,
        "first_retrieved_at": row.first_retrieved_at,
        "hits": ranked(row.hits.0),
    })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::web_search::testing::{hit, FakeProvider};
    use crate::tools::web_search::SearchProvider;
    use axum::response::IntoResponse;
    use sqlx::PgPool;
    use std::sync::Arc;

    fn request(query: &str) -> WebSearchRequest {
        WebSearchRequest {
            query: query.into(),
            limit: None,
            freshness: Freshness::News,
            fresh: false,
        }
    }

    #[test]
    fn prepare_normalizes_the_query_and_bounds_the_limit() {
        let prepared = prepare(request("  Rust \t ASYNC\nruntime ")).expect("valid");
        assert_eq!(prepared.query, "rust async runtime");
        assert_eq!(prepared.limit, 6);
        assert_eq!(
            prepare(WebSearchRequest {
                limit: Some(40),
                ..request("q")
            })
            .unwrap()
            .limit,
            10
        );
        assert_eq!(prepare(request(" \n ")).unwrap_err(), "query is required");
        assert!(prepare(request(&"a".repeat(MAX_QUERY_CHARS + 1)))
            .unwrap_err()
            .contains("exceeds"));
    }

    #[test]
    fn cache_key_ignores_spelling_but_not_limit_or_freshness() {
        let key = |q: &str, limit, freshness| {
            prepare(WebSearchRequest {
                query: q.into(),
                limit: Some(limit),
                freshness,
                fresh: false,
            })
            .unwrap()
            .cache_key
        };
        let base = key("Rust async", 6, Freshness::News);
        assert_eq!(base, key("  rust   ASYNC ", 6, Freshness::News));
        assert_ne!(base, key("Rust async", 7, Freshness::News));
        assert_ne!(base, key("Rust async", 6, Freshness::Stable));
        assert_eq!(base.len(), 64);
    }

    #[test]
    fn evidence_id_is_a_content_address() {
        let hits = vec![hit(1), hit(2)];
        let id = evidence_id("q", "brave", &hits);
        assert_eq!(id, evidence_id("q", "brave", &hits.clone()));
        assert_ne!(id, evidence_id("q", "serper", &hits));
        assert_ne!(id, evidence_id("q", "brave", &hits[..1]));
        assert!(is_evidence_id(&id));
    }

    #[test]
    fn ttl_overrides_must_be_positive_integers() {
        assert_eq!(positive_secs(Some(" 120 ".into()), 5), 120);
        assert_eq!(positive_secs(Some("0".into()), 5), 5);
        assert_eq!(positive_secs(Some("-3".into()), 5), 5);
        assert_eq!(positive_secs(Some("soon".into()), 5), 5);
        assert_eq!(positive_secs(None, 5), 5);
    }

    const OPERATOR: &str = "web-search-operator";

    struct Fixture {
        pool: PgPool,
        company_id: Uuid,
        headers: HeaderMap,
    }

    impl Fixture {
        async fn new(pool: PgPool, slug: &str) -> Self {
            let company_id: Uuid = sqlx::query_scalar(
                "INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id",
            )
            .bind(slug)
            .fetch_one(&pool)
            .await
            .expect("seed company");
            let operator_id: Uuid = sqlx::query_scalar(
                "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,$2,'owner','active') RETURNING id",
            )
            .bind(company_id)
            .bind(OPERATOR)
            .fetch_one(&pool)
            .await
            .expect("seed operator");
            let token = format!("hsmp_web_search_{company_id}");
            sqlx::query(
                r#"INSERT INTO company_principal_tokens
                   (company_id,principal,token_hash,created_by,principal_kind,principal_id)
                   VALUES($1,$2,$3,'test','company_agent',$4)"#,
            )
            .bind(company_id)
            .bind(OPERATOR)
            .bind(super::super::work_package_governance::hash_principal_token(
                &token,
            ))
            .bind(operator_id)
            .execute(&pool)
            .await
            .expect("seed token");
            let mut headers = HeaderMap::new();
            headers.insert(
                super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                token.parse().expect("token header"),
            );
            Self {
                pool,
                company_id,
                headers,
            }
        }

        async fn search(
            &self,
            providers: Vec<Arc<dyn SearchProvider>>,
            request: WebSearchRequest,
        ) -> Result<Value, ApiError> {
            let state = ConsoleState::new(std::env::temp_dir(), Some(self.pool.clone()));
            TEST_PROVIDER_CHAIN
                .scope(
                    Arc::new(ProviderChain::new(providers)),
                    post_web_search(
                        State(state),
                        Path(self.company_id),
                        self.headers.clone(),
                        Extension(VerifiedMutationAdmission {
                            company_id: self.company_id,
                            actor: OPERATOR.into(),
                            platform_authority: false,
                        }),
                        Json(request),
                    ),
                )
                .await
                .map(|Json(body)| body)
        }

        async fn count(&self, sql: &str) -> i64 {
            let mut tx =
                company_os_core::database::begin_tenant_transaction(&self.pool, self.company_id)
                    .await
                    .expect("tenant transaction");
            let n = sqlx::query_scalar(sql)
                .bind(self.company_id)
                .fetch_one(&mut *tx)
                .await
                .expect("count");
            tx.commit().await.expect("commit count");
            n
        }

        async fn receipts(&self) -> Vec<Value> {
            sqlx::query_scalar::<_, SqlxJson<Value>>(
                "SELECT payload FROM governance_events WHERE company_id=$1 AND action='web_search_served' ORDER BY created_at, id",
            )
            .bind(self.company_id)
            .fetch_all(&self.pool)
            .await
            .expect("receipts")
            .into_iter()
            .map(|p| p.0)
            .collect()
        }
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_repeated_query_is_served_from_cache_without_calling_a_provider(pool: PgPool) {
        let f = Fixture::new(pool, "web-search-cache-hit").await;
        let provider = FakeProvider::new("brave", Ok(vec![hit(1), hit(2)]));

        let first = f
            .search(vec![provider.clone()], request("Rust async runtime"))
            .await
            .expect("first search");
        assert_eq!(first["cache"]["status"], "miss", "{first}");
        assert_eq!(first["provider"], "brave");
        assert_eq!(first["provider_calls"], 1);
        assert_eq!(first["hits"][0]["rank"], 1);
        assert_eq!(first["hits"][0]["url"], "https://example.com/1");
        let evidence_id = first["evidence_id"]
            .as_str()
            .expect("evidence id")
            .to_string();
        assert_eq!(
            first["evidence_ref"],
            format!("web_search_evidence:{evidence_id}")
        );

        let second = f
            .search(vec![provider.clone()], request("  rust ASYNC   runtime"))
            .await
            .expect("second search");
        assert_eq!(second["cache"]["status"], "hit", "{second}");
        assert_eq!(second["evidence_id"], evidence_id.as_str());
        assert_eq!(second["provider_calls"], 0);
        assert_eq!(second["hits"], first["hits"]);
        assert_eq!(
            provider.calls(),
            1,
            "a cache hit must not call the provider"
        );

        let receipts = f.receipts().await;
        let statuses: Vec<&str> = receipts
            .iter()
            .map(|r| r["cache_status"].as_str().unwrap_or("?"))
            .collect();
        assert_eq!(
            statuses,
            vec!["miss", "hit"],
            "one receipt per served search"
        );
        assert_eq!(
            f.count("SELECT count(*) FROM company_web_search_evidence WHERE company_id=$1")
                .await,
            1
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn fresh_bypasses_the_cache_and_an_expired_entry_is_searched_again(pool: PgPool) {
        let f = Fixture::new(pool, "web-search-expiry").await;
        let provider = FakeProvider::new("serper", Ok(vec![hit(3)]));
        let providers = || vec![provider.clone() as Arc<dyn SearchProvider>];

        f.search(providers(), request("q")).await.expect("miss");
        let bypass = f
            .search(
                providers(),
                WebSearchRequest {
                    fresh: true,
                    ..request("q")
                },
            )
            .await
            .expect("bypass");
        assert_eq!(bypass["cache"]["status"], "bypass");
        assert_eq!(provider.calls(), 2);

        let mut tx = company_os_core::database::begin_tenant_transaction(&f.pool, f.company_id)
            .await
            .expect("tenant transaction");
        sqlx::query("UPDATE company_web_search_cache SET expires_at = now() - interval '1 second' WHERE company_id=$1")
            .bind(f.company_id)
            .execute(&mut *tx)
            .await
            .expect("expire cache");
        tx.commit().await.expect("commit expiry");

        let after = f.search(providers(), request("q")).await.expect("refetch");
        assert_eq!(after["cache"]["status"], "miss", "{after}");
        assert_eq!(
            provider.calls(),
            3,
            "an expired entry must be searched again"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn the_cache_is_scoped_to_one_company(pool: PgPool) {
        let a = Fixture::new(pool.clone(), "web-search-tenant-a").await;
        let b = Fixture::new(pool, "web-search-tenant-b").await;
        let provider = FakeProvider::new("brave", Ok(vec![hit(4)]));

        a.search(vec![provider.clone()], request("shared question"))
            .await
            .expect("company a");
        let other = b
            .search(vec![provider.clone()], request("shared question"))
            .await
            .expect("company b");
        assert_eq!(other["cache"]["status"], "miss", "{other}");
        assert_eq!(
            provider.calls(),
            2,
            "company b must not read company a's cache"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn evidence_is_append_only_and_readable_by_its_reference(pool: PgPool) {
        let f = Fixture::new(pool, "web-search-evidence").await;
        let served = f
            .search(
                vec![FakeProvider::new("brave", Ok(vec![hit(5)]))],
                request("q"),
            )
            .await
            .expect("search");
        let evidence_id = served["evidence_id"].as_str().unwrap().to_string();

        let mut tx = company_os_core::database::begin_tenant_transaction(&f.pool, f.company_id)
            .await
            .expect("tenant transaction");
        let error = sqlx::query(
            "UPDATE company_web_search_evidence SET provider='edited' WHERE company_id=$1",
        )
        .bind(f.company_id)
        .execute(&mut *tx)
        .await
        .expect_err("evidence must be immutable");
        assert!(error.to_string().contains("append-only"), "{error}");
        drop(tx);

        let state = ConsoleState::new(std::env::temp_dir(), Some(f.pool.clone()));
        let response = get_web_search_evidence(
            State(state),
            Path((f.company_id, evidence_id.clone())),
            f.headers.clone(),
        )
        .await
        .into_response();
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
            .await
            .expect("body");
        let body: Value = serde_json::from_slice(&bytes).expect("json");
        assert_eq!(body["evidence_ref"], served["evidence_ref"]);
        assert_eq!(body["hits"], served["hits"]);
        assert_eq!(body["provider"], "brave");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_failed_or_invalid_search_writes_nothing(pool: PgPool) {
        let f = Fixture::new(pool, "web-search-failure").await;
        let (status, body) = f
            .search(
                vec![
                    FakeProvider::new("searxng", Err("connection refused".into())),
                    FakeProvider::new("duckduckgo", Ok(vec![])),
                ],
                request("q"),
            )
            .await
            .expect_err("no provider answers");
        assert_eq!(status, StatusCode::BAD_GATEWAY);
        assert_eq!(body["attempts"].as_array().map(Vec::len), Some(2));

        let (status, _) = f
            .search(
                vec![FakeProvider::new("brave", Ok(vec![hit(1)]))],
                request("   "),
            )
            .await
            .expect_err("empty query");
        assert_eq!(status, StatusCode::BAD_REQUEST);

        assert!(
            f.receipts().await.is_empty(),
            "no receipt without a served search"
        );
        assert_eq!(
            f.count("SELECT count(*) FROM company_web_search_evidence WHERE company_id=$1")
                .await,
            0
        );
        assert_eq!(
            f.count("SELECT count(*) FROM company_web_search_cache WHERE company_id=$1")
                .await,
            0
        );
    }
}
