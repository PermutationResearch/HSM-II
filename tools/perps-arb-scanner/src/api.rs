//! Product API for institutions and agents. Market data is read-only; the only
//! write surface records paper fills and funding events, never venue orders.
//!
//! - API keys: bearer tokens stored only as SHA-256 hashes, each with scopes
//!   (`read`, `stream`, `mcp`, `paper`) and a per-key token-bucket rate limit.
//! - Versioned REST under `/v1` (OpenAPI 3.1 at `/v1/openapi.json`), SSE at `/v1/stream`.
//! - MCP over Streamable HTTP at `/mcp`: stateless, speaking the 2026-07-28
//!   protocol (`server/discover`, per-request version) and the 2025-era
//!   `initialize` handshake, so current and older agent clients both work.
//!
//! Without a keys file the API runs in local development mode (loopback only,
//! no auth). Binding a non-loopback address requires keys.

use crate::{
    lst_venues::{self, VenueBook},
    radar::Radar,
    report,
    strategy::StrategySnapshot,
};
use anyhow::{ensure, Context, Result};
use axum::{
    extract::{Path, Query, Request, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
    Json,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::Path as FsPath,
    sync::{Arc, Mutex},
    time::Instant,
};
use subtle::ConstantTimeEq;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize, Serialize, clap::ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    Read,
    Stream,
    Mcp,
    Paper,
}

#[derive(Debug, Deserialize)]
struct KeyFile {
    keys: Vec<KeyEntry>,
}

#[derive(Debug, Deserialize)]
struct KeyEntry {
    id: String,
    /// Hex SHA-256 of the bearer token. The token itself is never stored.
    sha256: String,
    scopes: Vec<Scope>,
    #[serde(default = "default_rpm")]
    requests_per_minute: u32,
}

fn default_rpm() -> u32 {
    600
}

struct ApiKey {
    id: String,
    hash: [u8; 32],
    scopes: HashSet<Scope>,
    requests_per_minute: u32,
}

struct Bucket {
    tokens: f64,
    refilled_at: Instant,
}

pub struct Auth {
    keys: Vec<ApiKey>,
    buckets: Mutex<HashMap<String, Bucket>>,
    /// Stake-for-access wallet keys (src/access.rs), when configured.
    access: Option<Arc<crate::access::Access>>,
}

pub enum Denied {
    Unauthenticated,
    Forbidden(Scope),
    RateLimited {
        retry_after_secs: u64,
    },
    /// A wallet key whose current stake meets no tier.
    InsufficientStake(String),
    /// The wallet's stake could not be read.
    StakeUnavailable(String),
}

impl Auth {
    #[cfg(test)]
    pub fn load(path: &FsPath) -> Result<Arc<Self>> {
        Self::new(Some(path), None)
    }

    /// Static keys from `keys_path`, stake-for-access wallet keys, or both.
    pub fn new(
        keys_path: Option<&FsPath>,
        access: Option<Arc<crate::access::Access>>,
    ) -> Result<Arc<Self>> {
        let keys = match keys_path {
            Some(path) => Self::load_keys(path)?,
            None => Vec::new(),
        };
        ensure!(
            !keys.is_empty() || access.is_some(),
            "no API keys and no stake-for-access configured"
        );
        Ok(Arc::new(Self {
            keys,
            buckets: Mutex::new(HashMap::new()),
            access,
        }))
    }

    pub fn access(&self) -> Option<&Arc<crate::access::Access>> {
        self.access.as_ref()
    }

    fn load_keys(path: &FsPath) -> Result<Vec<ApiKey>> {
        let text =
            fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        let file: KeyFile =
            toml::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
        ensure!(!file.keys.is_empty(), "{} defines no keys", path.display());
        let mut ids = HashSet::new();
        let keys = file
            .keys
            .into_iter()
            .map(|entry| {
                ensure!(
                    ids.insert(entry.id.clone()),
                    "duplicate key id {}",
                    entry.id
                );
                let hash: [u8; 32] = hex::decode(&entry.sha256)
                    .ok()
                    .and_then(|bytes| bytes.try_into().ok())
                    .with_context(|| {
                        format!("key {}: sha256 must be 64 hex characters", entry.id)
                    })?;
                ensure!(
                    entry.requests_per_minute > 0,
                    "key {}: requests_per_minute must be positive",
                    entry.id
                );
                Ok(ApiKey {
                    id: entry.id,
                    hash,
                    scopes: entry.scopes.into_iter().collect(),
                    requests_per_minute: entry.requests_per_minute,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(keys)
    }

    /// Checks the bearer token (a static key, else a stake-for-access wallet
    /// key at its current tier), the scope and the key's rate limit.
    pub async fn check(
        &self,
        headers: &HeaderMap,
        scope: Scope,
    ) -> std::result::Result<String, Denied> {
        self.authorize(headers, scope, true).await
    }

    pub async fn authorize(
        &self,
        headers: &HeaderMap,
        scope: Scope,
        consume: bool,
    ) -> std::result::Result<String, Denied> {
        let token = headers
            .get(header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.strip_prefix("Bearer "))
            .ok_or(Denied::Unauthenticated)?;
        let presented: [u8; 32] = Sha256::digest(token.trim().as_bytes()).into();
        // Compare against every key in constant time; never short-circuit on a match.
        let mut matched: Option<&ApiKey> = None;
        for key in &self.keys {
            if bool::from(key.hash.ct_eq(&presented)) {
                matched = Some(key);
            }
        }
        let (id, scopes, requests_per_minute) = match matched {
            Some(key) => (key.id.clone(), key.scopes.clone(), key.requests_per_minute),
            None => {
                use crate::access::AccessError;
                let access = self.access.as_ref().ok_or(Denied::Unauthenticated)?;
                match access.entitlement(&presented).await {
                    None => return Err(Denied::Unauthenticated),
                    Some(Ok(entitled)) => (
                        entitled.key_id,
                        entitled.scopes,
                        entitled.requests_per_minute,
                    ),
                    Some(Err(error @ AccessError::BelowMinimum { .. })) => {
                        return Err(Denied::InsufficientStake(error.message(access.decimals())))
                    }
                    Some(Err(error)) => {
                        return Err(Denied::StakeUnavailable(error.message(access.decimals())))
                    }
                }
            }
        };
        if !scopes.contains(&scope) {
            return Err(Denied::Forbidden(scope));
        }
        if !consume {
            return Ok(id);
        }
        let mut buckets = self
            .buckets
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let capacity = f64::from(requests_per_minute);
        let bucket = buckets.entry(id.clone()).or_insert(Bucket {
            tokens: capacity,
            refilled_at: Instant::now(),
        });
        let refill = bucket.refilled_at.elapsed().as_secs_f64() * capacity / 60.0;
        bucket.tokens = (bucket.tokens + refill).min(capacity);
        bucket.refilled_at = Instant::now();
        if bucket.tokens < 1.0 {
            let retry_after_secs = ((1.0 - bucket.tokens) * 60.0 / capacity).ceil().max(1.0) as u64;
            return Err(Denied::RateLimited { retry_after_secs });
        }
        bucket.tokens -= 1.0;
        Ok(id)
    }
}

/// A new random token and its keys-file entry. The token is shown once.
pub fn new_key(id: &str, scopes: &[Scope], requests_per_minute: u32) -> Result<(String, String)> {
    let mut random = [0_u8; 32];
    fs::File::open("/dev/urandom")
        .and_then(|mut file| std::io::Read::read_exact(&mut file, &mut random))
        .context("reading /dev/urandom")?;
    let token = format!("arb_{}", hex::encode(random));
    let hash = hex::encode(Sha256::digest(token.as_bytes()));
    let scope_list = scopes
        .iter()
        .map(|scope| {
            format!(
                "\"{}\"",
                match scope {
                    Scope::Read => "read",
                    Scope::Stream => "stream",
                    Scope::Mcp => "mcp",
                    Scope::Paper => "paper",
                }
            )
        })
        .collect::<Vec<_>>()
        .join(", ");
    let entry = format!("[[keys]]\nid = \"{id}\"\nsha256 = \"{hash}\"\nscopes = [{scope_list}]\nrequests_per_minute = {requests_per_minute}\n");
    Ok((token, entry))
}

#[derive(Clone)]
pub struct Guard {
    pub auth: Option<Arc<Auth>>,
    pub scope: Scope,
}

/// Axum middleware: open when no keys are configured, otherwise enforces key,
/// scope and rate limit.
pub async fn guard(State(guard): State<Guard>, request: Request, next: Next) -> Response {
    let Some(auth) = &guard.auth else {
        return next.run(request).await;
    };
    match auth.check(request.headers(), guard.scope).await {
        Ok(_) => next.run(request).await,
        Err(Denied::Unauthenticated) => (
            StatusCode::UNAUTHORIZED,
            [(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"))],
            Json(json!({"error": "missing or invalid API key"})),
        )
            .into_response(),
        Err(Denied::Forbidden(scope)) => (
            StatusCode::FORBIDDEN,
            Json(json!({"error": format!("key lacks the {scope:?} scope")})),
        )
            .into_response(),
        Err(Denied::InsufficientStake(message)) => {
            (StatusCode::FORBIDDEN, Json(json!({"error": message}))).into_response()
        }
        Err(Denied::StakeUnavailable(message)) => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": message})),
        )
            .into_response(),
        Err(Denied::RateLimited { retry_after_secs }) => (
            StatusCode::TOO_MANY_REQUESTS,
            [(header::RETRY_AFTER, HeaderValue::from(retry_after_secs))],
            Json(json!({"error": "rate limit exceeded", "retry_after_secs": retry_after_secs})),
        )
            .into_response(),
    }
}

pub const OPENAPI: &str = include_str!("openapi.json");

// ------------------------------------------------------ stake-for-access ----

#[derive(Deserialize)]
pub struct ChallengeRequest {
    address: String,
}

#[derive(Deserialize)]
pub struct KeyRequest {
    address: String,
    signature: String,
}

fn access_unconfigured() -> Response {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        Json(json!({"error": "stake-for-access is not configured on this server ([access] in the config)"})),
    )
        .into_response()
}

fn parse_address(text: &str) -> Option<alloy_primitives::Address> {
    text.trim().parse().ok()
}

fn bad_address() -> Response {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({"error": "address must be a 0x-prefixed 20-byte hex address"})),
    )
        .into_response()
}

/// `POST /v1/access/challenge`: the message a wallet signs to request a key.
pub async fn access_challenge(
    access: Option<Arc<crate::access::Access>>,
    request: ChallengeRequest,
) -> Response {
    let Some(access) = access else {
        return access_unconfigured();
    };
    let Some(address) = parse_address(&request.address) else {
        return bad_address();
    };
    match access.challenge(address) {
        Ok(mut body) => {
            body["tiers"] = json!(access.tiers());
            Json(body).into_response()
        }
        Err(error) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": format!("{error:#}")})),
        )
            .into_response(),
    }
}

/// `POST /v1/access/key`: verifies the signed challenge and the wallet's stake,
/// then returns an API key (once) for the tier that stake meets.
pub async fn access_key(
    access: Option<Arc<crate::access::Access>>,
    request: KeyRequest,
) -> Response {
    use crate::access::AccessError;
    let Some(access) = access else {
        return access_unconfigured();
    };
    let Some(address) = parse_address(&request.address) else {
        return bad_address();
    };
    match access.issue(address, &request.signature).await {
        Ok(body) => Json(body).into_response(),
        Err(error) => {
            let status = match error {
                AccessError::NoChallenge | AccessError::BadSignature(_) => StatusCode::UNAUTHORIZED,
                AccessError::BelowMinimum { .. } => StatusCode::FORBIDDEN,
                AccessError::StakeUnavailable(_) => StatusCode::SERVICE_UNAVAILABLE,
            };
            (
                status,
                Json(json!({"error": error.message(access.decimals())})),
            )
                .into_response()
        }
    }
}

#[derive(Deserialize)]
pub struct StrategyQuery {
    kind: Option<String>,
}

fn kind_matches(snapshot: &crate::strategy::StrategySnapshot, kind: Option<&str>) -> bool {
    kind.is_none_or(|kind| {
        serde_json::to_value(snapshot.kind)
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .as_deref()
            == Some(kind)
    })
}

pub async fn v1_strategies(
    State(radar): State<Arc<Radar>>,
    Query(query): Query<StrategyQuery>,
) -> impl IntoResponse {
    let list: Vec<_> = radar
        .strategies()
        .into_iter()
        .filter(|s| kind_matches(s, query.kind.as_deref()))
        .collect();
    Json(list)
}

pub async fn v1_strategy(State(radar): State<Arc<Radar>>, Path(id): Path<String>) -> Response {
    match radar.strategies().into_iter().find(|s| s.id == id) {
        Some(snapshot) => Json(snapshot).into_response(),
        None => (
            StatusCode::NOT_FOUND,
            Json(json!({"error": format!("no strategy {id}")})),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
pub struct VenueQuery {
    asset: Option<String>,
    size_sol: Option<f64>,
    size_usd: Option<f64>,
}

/// `GET /v1/venues`: every way into and out of an LST at a client's size.
/// Without `asset`, lists the LSTs with venue books and their capacity.
pub async fn v1_venues(
    State(radar): State<Arc<Radar>>,
    Query(query): Query<VenueQuery>,
) -> Response {
    let carries: Vec<StrategySnapshot> = radar
        .strategies()
        .into_iter()
        .filter(|s| s.id.starts_with("carry:"))
        .collect();
    let Some(asset) = query.asset.as_deref() else {
        return Json(json!({"assets": carries.iter().map(venue_summary).collect::<Vec<_>>()}))
            .into_response();
    };
    let id = format!("carry:{asset}");
    let Some(snapshot) = carries.iter().find(|s| s.id == id) else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({"error": format!("no LST {asset}")})),
        )
            .into_response();
    };
    match venue_answer(snapshot, query.size_sol, query.size_usd) {
        Ok(answer) => Json(answer).into_response(),
        Err((status, error)) => (status, Json(json!({"error": error}))).into_response(),
    }
}

fn venue_books_of(snapshot: &StrategySnapshot) -> Vec<VenueBook> {
    serde_json::from_value(snapshot.inputs["venue_books"].clone()).unwrap_or_default()
}

fn venue_summary(snapshot: &StrategySnapshot) -> Value {
    let sizes: Vec<f64> = venue_books_of(snapshot)
        .iter()
        .map(|b| b.size_sol)
        .collect();
    json!({
        "asset": snapshot.id.trim_start_matches("carry:"),
        "sizes_sol": sizes,
        "capacity_sol": snapshot.inputs["capacity_sol"],
        "capacity_usd": snapshot.capacity_usd,
        "updated_at_unix_ms": snapshot.updated_at_unix_ms,
    })
}

fn lst_profiles(radar: &Radar) -> Vec<crate::stake_pools::PoolProfile> {
    radar
        .datasets("lst_pool:")
        .into_iter()
        .filter_map(|value| serde_json::from_value(value).ok())
        .collect()
}

fn lst_profile_summary(profile: &crate::stake_pools::PoolProfile) -> Value {
    let mut value = serde_json::to_value(profile).unwrap_or_else(|_| json!({}));
    if let Some(object) = value.as_object_mut() {
        object.remove("accepts_stake_from");
        object.insert(
            "accepts_stake_from_count".to_owned(),
            json!(profile.accepts_stake_from.len()),
        );
    }
    value
}

fn lsts_answer(radar: &Radar) -> std::result::Result<Value, String> {
    let profiles = lst_profiles(radar);
    if profiles.is_empty() {
        return Err("Sanctum SPL stake-pool profiles are not available yet".to_owned());
    }
    let updated_at_unix_ms = profiles
        .iter()
        .map(|profile| profile.updated_at_unix_ms)
        .max()
        .unwrap_or_default();
    Ok(json!({
        "lsts": profiles.iter().map(lst_profile_summary).collect::<Vec<_>>(),
        "count": profiles.len(),
        "updated_at_unix_ms": updated_at_unix_ms,
        "note": "Profiles come from Sanctum's SPL stake-pool list and on-chain pool/validator accounts. Stake routes require an active validator and a public stake-deposit authority.",
    }))
}

fn stake_routes_answer(
    radar: &Radar,
    vote: &str,
    account_sol: f64,
) -> std::result::Result<Value, String> {
    use solana_sdk::pubkey::Pubkey;
    use std::str::FromStr;

    let vote = Pubkey::from_str(vote).map_err(|_| "vote must be a Solana public key".to_owned())?;
    let lamports = account_sol * 1e9;
    if !account_sol.is_finite()
        || account_sol <= 0.0
        || !lamports.is_finite()
        || lamports < 1.0
        || lamports > u64::MAX as f64
    {
        return Err("account_sol must be positive and represent at least one lamport".to_owned());
    }
    let profiles = lst_profiles(radar);
    if profiles.is_empty() {
        return Err("Sanctum SPL stake-pool profiles are not available yet".to_owned());
    }
    let vote = vote.to_string();
    let routes = crate::stake_pools::stake_routes(&profiles, &vote, account_sol);
    Ok(json!({
        "vote": vote,
        "account_sol": account_sol,
        "routes": routes,
        "note": "Estimates the LST minted for this delegated stake account at each pool's current exchange rate and fees. The validator must be active and the pool's stake deposit authority must be public; no market sale, signing or submission is included.",
    }))
}

#[derive(Deserialize)]
pub struct StakeRoutesQuery {
    vote: String,
    account_sol: f64,
}

/// `GET /v1/lsts`: refreshed Sanctum SPL stake-pool profiles.
pub async fn v1_lsts(State(radar): State<Arc<Radar>>) -> Response {
    match lsts_answer(&radar) {
        Ok(answer) => Json(answer).into_response(),
        Err(error) => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": error})),
        )
            .into_response(),
    }
}

/// `GET /v1/stake-routes`: pools that can accept an account delegated to `vote`.
pub async fn v1_stake_routes(
    State(radar): State<Arc<Radar>>,
    Query(query): Query<StakeRoutesQuery>,
) -> Response {
    if lst_profiles(&radar).is_empty() {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "Sanctum SPL stake-pool profiles are not available yet"})),
        )
            .into_response();
    }
    match stake_routes_answer(&radar, &query.vote, query.account_sol) {
        Ok(answer) => Json(answer).into_response(),
        Err(error) => (StatusCode::BAD_REQUEST, Json(json!({"error": error}))).into_response(),
    }
}

/// `POST /v1/lst-routes/build`: returns a fresh simulated transaction for the
/// caller's wallet to sign. The server never signs or broadcasts it.
pub async fn build_lst_transaction(
    builder: Option<Arc<crate::lst_wallet::Builder>>,
    radar: Arc<Radar>,
    request: crate::lst_wallet::BuildRequest,
) -> Response {
    let Some(builder) = builder else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "Solana transaction building is not configured"})),
        )
            .into_response();
    };
    match builder.build(&radar, request).await {
        Ok(transaction) => Json(transaction).into_response(),
        Err(error) => (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({"error": format!("{error:#}")})),
        )
            .into_response(),
    }
}

/// The venue book for the requested size (the smallest tested size at or above
/// it), plus the carry capacity. `size_usd` is converted with the snapshot's SOL price.
fn venue_answer(
    snapshot: &StrategySnapshot,
    size_sol: Option<f64>,
    size_usd: Option<f64>,
) -> Result<Value, (StatusCode, String)> {
    let books = venue_books_of(snapshot);
    if books.is_empty() {
        return Err((
            StatusCode::NOT_FOUND,
            "no venue books yet (exchange rate unknown)".to_owned(),
        ));
    }
    let sol_usd = snapshot.inputs["sol_usd"].as_f64();
    let requested = match (size_sol, size_usd, sol_usd) {
        (Some(sol), _, _) => sol,
        (None, Some(usd), Some(price)) if price > 0.0 => usd / price,
        (None, Some(_), _) => {
            return Err((
                StatusCode::SERVICE_UNAVAILABLE,
                "no SOL/USD price to convert size_usd".to_owned(),
            ))
        }
        (None, None, _) => 0.0,
    };
    if !requested.is_finite() || requested < 0.0 {
        return Err((
            StatusCode::BAD_REQUEST,
            "size must be a non-negative number".to_owned(),
        ));
    }
    let book = lst_venues::book_for_size(&books, requested).expect("books is not empty");
    Ok(json!({
        "asset": snapshot.id.trim_start_matches("carry:"),
        "requested_size_sol": requested,
        "book": book,
        "capacity_sol": snapshot.inputs["capacity_sol"],
        "capacity_usd": snapshot.capacity_usd,
        "sol_usd": sol_usd,
        "updated_at_unix_ms": snapshot.updated_at_unix_ms,
        "note": "book is for the smallest tested size at or above the request (or the largest tested); \
                 costs are bps vs the stake pool's exchange rate, estimates at observation time, not fills",
    }))
}

const DRY_RUN_NOTE: &str = "Simulations of the exact transaction a route would send; nothing was signed or sent. \
    The last 200 are kept in memory; QuestDB tables exec_dry_runs (Solana) and rh_exec_dry_runs (Robinhood Chain) keep them all.";

#[derive(Deserialize)]
pub struct DryRunQuery {
    chain: Option<String>,
    limit: Option<usize>,
}

/// `GET /v1/dry-runs`: recent dry-run executor results, newest first.
pub async fn v1_dry_runs(
    State(radar): State<Arc<Radar>>,
    Query(query): Query<DryRunQuery>,
) -> Response {
    let limit = query.limit.unwrap_or(50).clamp(1, 200);
    Json(json!({"dry_runs": radar.dry_runs(limit, query.chain.as_deref()), "note": DRY_RUN_NOTE}))
        .into_response()
}

const PAPER_LEDGER_NOTE: &str = "Paper ledger records observations and explicitly reported simulated fills/funding. It never submits orders. Entry cashflow is not realized P&L; a close mark is required to calculate P&L.";

#[derive(Debug, Deserialize)]
pub struct PaperQuery {
    limit: Option<usize>,
}

pub async fn v1_paper_trades(
    State(radar): State<Arc<Radar>>,
    Query(query): Query<PaperQuery>,
) -> Response {
    let limit = query.limit.unwrap_or(100).clamp(1, 500);
    Json(json!({"trades": radar.paper_trades(limit), "recovery_error": radar.paper_recovery_error(), "note": PAPER_LEDGER_NOTE})).into_response()
}

pub async fn record_paper_fill(
    State(radar): State<Arc<Radar>>,
    Json(request): Json<crate::paper::PaperFillRequest>,
) -> Response {
    match radar.record_paper_fill(request) {
        Ok(trade) => Json(json!({"trade": trade, "note": PAPER_LEDGER_NOTE})).into_response(),
        Err(error) => (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({"error": error.to_string()})),
        )
            .into_response(),
    }
}

pub async fn record_paper_funding(
    State(radar): State<Arc<Radar>>,
    Json(request): Json<crate::paper::PaperFundingRequest>,
) -> Response {
    match radar.record_paper_funding(request) {
        Ok(trade) => Json(json!({"trade": trade, "note": PAPER_LEDGER_NOTE})).into_response(),
        Err(error) => (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({"error": error.to_string()})),
        )
            .into_response(),
    }
}

pub async fn openapi() -> impl IntoResponse {
    ([(header::CONTENT_TYPE, "application/json")], OPENAPI)
}

// ---------------------------------------------------------------- MCP ----

/// Newest first. 2026-07-28 uses `server/discover`; older versions `initialize`.
pub const MCP_VERSIONS: [&str; 4] = ["2026-07-28", "2025-11-25", "2025-06-18", "2025-03-26"];
#[cfg(test)]
const MODERN: &str = "2026-07-28";
const VERSION_META: &str = "io.modelcontextprotocol/protocolVersion";
const INSTRUCTIONS: &str = "Read-only market intelligence: live strategies and route observations, Sanctum stake-pool profiles, venue health, and dry-run results. For recent_signals, treat agent_assessment.action as the gate: do_not_trade is a no-go, refresh_and_simulate requires fresh quotes plus a passing simulation, manual_two_leg_review requires prefunded inventory and independent-fill review, and basis_hedge_review is not riskless arbitrage. A positive net_edge_quote covers only costs modeled by that lane; null means costs are incomplete. The paper ledger can store explicitly reported simulated fills and signed funding cashflows, including independent partial fills on each leg. Paper records never sign or submit orders; entry cashflow is not realized P&L.";

fn tools() -> Value {
    json!([
        {
            "name": "list_strategies",
            "description": "Live snapshot of every strategy: carry APY %, arbitrage edge in bps, market-making markout, capacity in USD, status, inputs and risks.",
            "inputSchema": {"type": "object", "properties": {"kind": {"type": "string", "enum": ["carry", "arbitrage", "market_making", "leverage"]}}, "additionalProperties": false}
        },
        {
            "name": "get_strategy",
            "description": "One strategy snapshot by id (e.g. carry:JitoSOL, atomic:SOL_USDC, hl_mm:BTC).",
            "inputSchema": {"type": "object", "properties": {"id": {"type": "string"}}, "required": ["id"], "additionalProperties": false}
        },
        {
            "name": "recent_signals",
            "description": "Most recent route signals, newest first, optionally for one lane (solana_atomic, rh_stocks, solana_cex_dex). Follow each signal's agent_assessment.action: do_not_trade is a no-go; refresh_and_simulate needs fresh quotes and a successful simulation; manual_two_leg_review requires prefunded inventory and independent-fill review; basis_hedge_review is a basis trade, not riskless arbitrage. gross_edge_quote includes swap price impact and pool fees already reflected by each lane's quote, but is before other modeled costs. net_edge_quote includes only explicitly modeled/configured costs; null means do not trade. Open detail.economics and agent_assessment.limitations before deciding. LST carry and market making report through list_strategies.",
            "inputSchema": {"type": "object", "properties": {"limit": {"type": "integer", "minimum": 1, "maximum": 500}, "lane": {"type": "string"}}, "additionalProperties": false}
        },
        {
            "name": "phoenix_history",
            "description": "Historical Phoenix fill activity, funding payment counts and decoder coverage from solos-data. Never live quotes or funding rates. Inspect source coverage and limitations.",
            "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false}
        },
        {
            "name": "radar_status",
            "description": "Venue and feed health, signal counts and recording state.",
            "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false}
        },
        {
            "name": "find_venues",
            "description": "LST venue finder: every way into and out of a liquid-staking token (stake-pool deposit, DEX buy/sell per pool, unstake) at a size, with all-in cost in bps vs the stake pool's exchange rate and the carry's capacity. Without asset, lists the LSTs that have venue books.",
            "inputSchema": {"type": "object", "properties": {"asset": {"type": "string", "description": "LST symbol, e.g. JitoSOL"}, "size_sol": {"type": "number", "minimum": 0}, "size_usd": {"type": "number", "minimum": 0}}, "additionalProperties": false}
        },
        {
            "name": "list_lsts",
            "description": "Current Sanctum SPL stake-pool profiles: exchange rate, fees, TVL, pool update epoch, validator concentration and count of active validators that accept stake-account deposits.",
            "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false}
        },
        {
            "name": "find_stake_routes",
            "description": "Estimate the LST received by depositing a stake account delegated to a vote account into each public SPL stake pool that currently accepts that validator.",
            "inputSchema": {"type": "object", "properties": {"vote": {"type": "string", "description": "Validator vote account public key"}, "account_sol": {"type": "number", "exclusiveMinimum": 0, "description": "Total lamports in the stake account, expressed in SOL"}}, "required": ["vote", "account_sol"], "additionalProperties": false}
        },
        {
            "name": "recent_dry_runs",
            "description": "Recent dry-run executions, newest first: the exact transaction each approved route would send, simulated on mainnet (Solana: v0 transaction with a Lighthouse profit guard and Jito/Helius Sender payloads; Robinhood Chain: PoolArbExecutor.execute at the quoted block). Outcome, quoted vs simulated result, minimum profit, size and compute. Nothing is signed or sent.",
            "inputSchema": {"type": "object", "properties": {"chain": {"type": "string", "enum": ["solana", "robinhood_chain"]}, "limit": {"type": "integer", "minimum": 1, "maximum": 200}}, "additionalProperties": false}
        },
        {
            "name": "paper_trades",
            "description": "Paper candidate ledger, newest first. Shows each route's buy and sell fill totals independently, unmatched base exposure, fee confidence and funding status. Candidates start as observations, never as fills. The ledger never sends orders.",
            "inputSchema": {"type": "object", "properties": {"limit": {"type": "integer", "minimum": 1, "maximum": 500}}, "additionalProperties": false}
        },
        {
            "name": "record_paper_fill",
            "description": "Append one simulated partial or complete fill to a paper trade leg. This only records data; it never builds, signs, or submits an order. Unknown fees remain unknown.",
            "inputSchema": {"type": "object", "properties": {"event_id": {"type": "string", "minLength": 1, "maxLength": 256}, "trade_id": {"type": "string"}, "leg_id": {"type": "string", "enum": ["buy", "sell"]}, "quantity_base": {"type": "string"}, "price_quote": {"type": "string"}, "fee_quote": {"type": ["string", "null"]}, "reported_at_unix_ms": {"type": ["integer", "null"]}, "source": {"type": ["string", "null"]}}, "required": ["event_id", "trade_id", "leg_id", "quantity_base", "price_quote"], "additionalProperties": false}
        },
        {
            "name": "record_paper_funding",
            "description": "Append a signed funding cashflow to a paper perpetual leg (positive received, negative paid). Spot legs reject funding. This only records data and never submits orders.",
            "inputSchema": {"type": "object", "properties": {"event_id": {"type": "string", "minLength": 1, "maxLength": 256}, "trade_id": {"type": "string"}, "leg_id": {"type": "string", "enum": ["buy", "sell"]}, "cashflow_quote": {"type": "string"}, "funding_rate": {"type": ["string", "null"]}, "reported_at_unix_ms": {"type": ["integer", "null"]}, "source": {"type": ["string", "null"]}}, "required": ["event_id", "trade_id", "leg_id", "cashflow_quote"], "additionalProperties": false}
        },
        {
            "name": "route_report",
            "description": "Per-route summary of this session's signals: counts, episodes, max and median edge.",
            "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false}
        }
    ])
}

fn call_tool(radar: &Radar, name: &str, arguments: &Value) -> std::result::Result<Value, String> {
    match name {
        "list_strategies" => {
            let kind = arguments.get("kind").and_then(Value::as_str);
            let list: Vec<_> = radar
                .strategies()
                .into_iter()
                .filter(|s| kind_matches(s, kind))
                .collect();
            Ok(json!({"strategies": list}))
        }
        "get_strategy" => {
            let id = arguments
                .get("id")
                .and_then(Value::as_str)
                .ok_or("missing id")?;
            let snapshot = radar
                .strategies()
                .into_iter()
                .find(|s| s.id == id)
                .ok_or(format!("no strategy {id}"))?;
            Ok(serde_json::to_value(snapshot).map_err(|e| e.to_string())?)
        }
        "recent_signals" => {
            let limit = arguments
                .get("limit")
                .and_then(Value::as_u64)
                .unwrap_or(50)
                .clamp(1, 500) as usize;
            let lane = arguments.get("lane").and_then(Value::as_str);
            Ok(json!({"signals": radar.recent(limit, lane)}))
        }
        "phoenix_history" => Ok(crate::phoenix_history::current()),
        "radar_status" => Ok(json!({
            "mode": "read_only",
            "signals_published": radar.published_count(),
            "venues": radar.health(),
        })),
        "find_venues" => {
            let carries: Vec<StrategySnapshot> = radar
                .strategies()
                .into_iter()
                .filter(|s| s.id.starts_with("carry:"))
                .collect();
            let Some(asset) = arguments.get("asset").and_then(Value::as_str) else {
                return Ok(
                    json!({"assets": carries.iter().map(venue_summary).collect::<Vec<_>>()}),
                );
            };
            let snapshot = carries
                .iter()
                .find(|s| s.id == format!("carry:{asset}"))
                .ok_or(format!("no LST {asset}"))?;
            let size = |key: &str| arguments.get(key).and_then(Value::as_f64);
            venue_answer(snapshot, size("size_sol"), size("size_usd")).map_err(|(_, error)| error)
        }
        "list_lsts" => lsts_answer(radar),
        "find_stake_routes" => {
            let vote = arguments
                .get("vote")
                .and_then(Value::as_str)
                .ok_or("missing vote")?;
            let account_sol = arguments
                .get("account_sol")
                .and_then(Value::as_f64)
                .ok_or("missing account_sol")?;
            stake_routes_answer(radar, vote, account_sol)
        }
        "recent_dry_runs" => {
            let limit = arguments
                .get("limit")
                .and_then(Value::as_u64)
                .unwrap_or(50)
                .clamp(1, 200) as usize;
            let chain = arguments.get("chain").and_then(Value::as_str);
            Ok(json!({"dry_runs": radar.dry_runs(limit, chain), "note": DRY_RUN_NOTE}))
        }
        "paper_trades" => {
            let limit = arguments
                .get("limit")
                .and_then(Value::as_u64)
                .unwrap_or(100)
                .clamp(1, 500) as usize;
            Ok(
                json!({"trades": radar.paper_trades(limit), "recovery_error": radar.paper_recovery_error(), "note": PAPER_LEDGER_NOTE}),
            )
        }
        "record_paper_fill" => {
            let request =
                serde_json::from_value::<crate::paper::PaperFillRequest>(arguments.clone())
                    .map_err(|error| format!("invalid paper fill: {error}"))?;
            let trade = radar
                .record_paper_fill(request)
                .map_err(|error| error.to_string())?;
            Ok(json!({"trade": trade, "note": PAPER_LEDGER_NOTE}))
        }
        "record_paper_funding" => {
            let request =
                serde_json::from_value::<crate::paper::PaperFundingRequest>(arguments.clone())
                    .map_err(|error| format!("invalid paper funding event: {error}"))?;
            let trade = radar
                .record_paper_funding(request)
                .map_err(|error| error.to_string())?;
            Ok(json!({"trade": trade, "note": PAPER_LEDGER_NOTE}))
        }
        "route_report" => {
            let signals: Vec<_> = radar.recent(usize::MAX, None).into_iter().rev().collect();
            Ok(serde_json::to_value(report::summarize(&signals, None))
                .map_err(|e| e.to_string())?)
        }
        other => Err(format!("unknown tool {other}")),
    }
}

fn rpc_error(id: &Value, code: i64, message: &str, data: Option<Value>) -> Value {
    let mut error = json!({"code": code, "message": message});
    if let Some(data) = data {
        error["data"] = data;
    }
    json!({"jsonrpc": "2.0", "id": id, "error": error})
}

fn server_info() -> Value {
    json!({"name": "arb-radar", "version": env!("CARGO_PKG_VERSION")})
}

/// Handles one JSON-RPC message. `Ok(None)` means a notification (HTTP 202).
pub fn handle_mcp(
    radar: &Radar,
    header_version: Option<&str>,
    message: &Value,
) -> std::result::Result<Option<Value>, (StatusCode, String)> {
    let Some(method) = message.get("method").and_then(Value::as_str) else {
        return Err((
            StatusCode::BAD_REQUEST,
            "expected a single JSON-RPC request or notification".to_owned(),
        ));
    };
    let Some(id) = message.get("id") else {
        return Ok(None);
    };
    let params = message.get("params").cloned().unwrap_or(Value::Null);
    let meta_version = params
        .pointer(&format!("/_meta/{}", VERSION_META.replace('/', "~1")))
        .and_then(Value::as_str);
    if let (Some(header), Some(meta)) = (header_version, meta_version) {
        if header != meta {
            return Err((
                StatusCode::BAD_REQUEST,
                format!("MCP-Protocol-Version {header} does not match request metadata {meta}"),
            ));
        }
    }
    let requested = meta_version.or(header_version);
    if let Some(requested) = requested {
        if method != "initialize" && !MCP_VERSIONS.contains(&requested) {
            return Ok(Some(rpc_error(
                id,
                -32022,
                "Unsupported protocol version",
                Some(json!({"supported": MCP_VERSIONS, "requested": requested})),
            )));
        }
    }
    let result = match method {
        "initialize" => {
            let wanted = params
                .get("protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or("2025-06-18");
            let chosen = if MCP_VERSIONS[1..].contains(&wanted) {
                wanted
            } else {
                MCP_VERSIONS[1]
            };
            json!({
                "protocolVersion": chosen,
                "capabilities": {"tools": {"listChanged": false}},
                "serverInfo": server_info(),
                "instructions": INSTRUCTIONS,
            })
        }
        "server/discover" => json!({
            "resultType": "complete",
            "supportedVersions": MCP_VERSIONS,
            "capabilities": {"tools": {}},
            "_meta": {"io.modelcontextprotocol/serverInfo": server_info()},
            "instructions": INSTRUCTIONS,
            "ttlMs": 3_600_000,
            "cacheScope": "public",
        }),
        "ping" => json!({"resultType": "complete"}),
        "tools/list" => json!({"resultType": "complete", "tools": tools()}),
        "tools/call" => {
            let name = params
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let arguments = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            match call_tool(radar, name, &arguments) {
                Ok(value) => json!({
                    "resultType": "complete",
                    "content": [{"type": "text", "text": value.to_string()}],
                    "structuredContent": value,
                    "isError": false,
                }),
                Err(message) => json!({
                    "resultType": "complete",
                    "content": [{"type": "text", "text": message}],
                    "isError": true,
                }),
            }
        }
        _ => return Ok(Some(rpc_error(id, -32601, "Method not found", None))),
    };
    Ok(Some(json!({"jsonrpc": "2.0", "id": id, "result": result})))
}

fn mcp_response(outcome: std::result::Result<Option<Value>, (StatusCode, String)>) -> Response {
    match outcome {
        Ok(Some(response)) => Json(response).into_response(),
        Ok(None) => StatusCode::ACCEPTED.into_response(),
        Err((status, message)) => (status, Json(json!({"error": message}))).into_response(),
    }
}

/// `/mcp` with the gateway: Arb Radar's own protocol handling and tools, plus
/// the Robinhood Chain service's tools listed alongside and forwarded to it.
/// Local tools win a name clash.
pub async fn mcp_gateway(
    radar: Arc<Radar>,
    upstream: Option<Arc<crate::gateway::Upstream>>,
    auth: Option<Arc<Auth>>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    let Ok(message) = serde_json::from_slice::<Value>(&body) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(rpc_error(&Value::Null, -32700, "Parse error", None)),
        )
            .into_response();
    };
    let header_version = headers
        .get("mcp-protocol-version")
        .and_then(|v| v.to_str().ok());
    let paper_allowed = match &auth {
        Some(auth) => auth.authorize(&headers, Scope::Paper, false).await.is_ok(),
        None => true,
    };
    if message["method"] == "tools/call"
        && matches!(
            message.pointer("/params/name").and_then(Value::as_str),
            Some("record_paper_fill" | "record_paper_funding")
        )
        && !paper_allowed
    {
        return (
            StatusCode::FORBIDDEN,
            Json(rpc_error(
                &message["id"],
                -32001,
                "key lacks the Paper scope",
                None,
            )),
        )
            .into_response();
    }
    let mut outcome = handle_mcp(&radar, header_version, &message);
    if !paper_allowed {
        if let Ok(Some(reply)) = &mut outcome {
            if let Some(list) = reply
                .pointer_mut("/result/tools")
                .and_then(Value::as_array_mut)
            {
                list.retain(|tool| {
                    !matches!(
                        tool["name"].as_str(),
                        Some("record_paper_fill" | "record_paper_funding")
                    )
                });
            }
        }
    }
    let (Some(upstream), Ok(Some(mut reply))) = (upstream, outcome.clone()) else {
        return mcp_response(outcome);
    };
    if reply.get("result").is_none() {
        return Json(reply).into_response();
    }
    let local: Vec<String> = tools()
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|tool| tool["name"].as_str().map(str::to_owned))
        .collect();
    match message["method"].as_str() {
        Some("tools/list") => {
            let extra: Vec<Value> = upstream
                .tools()
                .await
                .into_iter()
                .filter(|tool| !local.iter().any(|name| tool["name"] == name.as_str()))
                .collect();
            if let Some(list) = reply["result"]["tools"].as_array_mut() {
                list.extend(extra);
            }
        }
        Some("tools/call") => {
            let name = message["params"]["name"].as_str().unwrap_or_default();
            let remote = !local.iter().any(|local| local == name)
                && upstream
                    .tools()
                    .await
                    .iter()
                    .any(|tool| tool["name"] == name);
            if remote {
                let arguments = message["params"]["arguments"].clone();
                let mut result = upstream.call(name, &arguments).await;
                result["resultType"] = json!("complete");
                reply["result"] = result;
            }
        }
        _ => {}
    }
    Json(reply).into_response()
}

/// `GET /v1/chain/{path}`: the Robinhood Chain service's `GET /api/{path}`.
pub async fn chain_api(
    upstream: Option<Arc<crate::gateway::Upstream>>,
    path: String,
    query: Option<String>,
) -> Response {
    let Some(upstream) = upstream else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "the Robinhood Chain gateway is not configured ([gateway] trenches_url)"})),
        )
            .into_response();
    };
    match upstream.get_api(&path, query.as_deref()).await {
        Ok((status, content_type, body)) => (
            StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_GATEWAY),
            [(header::CONTENT_TYPE, content_type)],
            body,
        )
            .into_response(),
        Err(error) if error.to_string() == "invalid path" => (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "invalid path"})),
        )
            .into_response(),
        Err(error) => (
            StatusCode::BAD_GATEWAY,
            Json(json!({"error": format!("{error:#}")})),
        )
            .into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn auth_with(token: &str, scopes: &[Scope], rpm: u32) -> Auth {
        Auth {
            keys: vec![ApiKey {
                id: "desk".to_owned(),
                hash: Sha256::digest(token.as_bytes()).into(),
                scopes: scopes.iter().copied().collect(),
                requests_per_minute: rpm,
            }],
            buckets: Mutex::new(HashMap::new()),
            access: None,
        }
    }

    fn bearer(token: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {token}")).unwrap(),
        );
        headers
    }

    #[tokio::test]
    async fn keys_are_checked_by_hash_scope_and_rate() {
        let auth = auth_with("arb_secret", &[Scope::Read], 2);
        assert!(matches!(
            auth.check(&HeaderMap::new(), Scope::Read).await,
            Err(Denied::Unauthenticated)
        ));
        assert!(matches!(
            auth.check(&bearer("arb_wrong"), Scope::Read).await,
            Err(Denied::Unauthenticated)
        ));
        assert!(matches!(
            auth.check(&bearer("arb_secret"), Scope::Mcp).await,
            Err(Denied::Forbidden(Scope::Mcp))
        ));
        assert_eq!(
            auth.check(&bearer("arb_secret"), Scope::Read)
                .await
                .ok()
                .as_deref(),
            Some("desk")
        );
        assert!(auth.check(&bearer("arb_secret"), Scope::Read).await.is_ok());
        assert!(
            matches!(
                auth.check(&bearer("arb_secret"), Scope::Read).await,
                Err(Denied::RateLimited { .. })
            ),
            "2 per minute"
        );
    }

    #[tokio::test]
    async fn generated_keys_round_trip_through_the_keys_file() {
        let (token, entry) =
            new_key("agent-1", &[Scope::Read, Scope::Mcp, Scope::Paper], 120).unwrap();
        assert!(token.starts_with("arb_") && token.len() == 68);
        assert!(
            !entry.contains(&token),
            "the keys file must hold only the hash"
        );
        let path = std::env::temp_dir().join(format!("keys-{}.toml", std::process::id()));
        fs::write(&path, &entry).unwrap();
        let auth = Auth::load(&path).unwrap();
        assert_eq!(
            auth.check(&bearer(&token), Scope::Mcp)
                .await
                .ok()
                .as_deref(),
            Some("agent-1")
        );
        assert_eq!(
            auth.check(&bearer(&token), Scope::Paper)
                .await
                .ok()
                .as_deref(),
            Some("agent-1")
        );
        let _ = fs::remove_file(path);
    }

    fn request(method: &str, params: Value) -> Value {
        json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params})
    }

    #[test]
    fn mcp_serves_modern_discovery_and_legacy_initialize() {
        let radar = Radar::new(1, None, false);
        let discover = handle_mcp(
            &radar,
            Some(MODERN),
            &request("server/discover", json!({"_meta": {VERSION_META: MODERN}})),
        )
        .unwrap()
        .unwrap();
        assert_eq!(discover["result"]["supportedVersions"][0], MODERN);
        let legacy = handle_mcp(&radar, None, &request("initialize", json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "c", "version": "1"}}))).unwrap().unwrap();
        assert_eq!(legacy["result"]["protocolVersion"], "2025-06-18");
        let unknown = handle_mcp(
            &radar,
            None,
            &request("initialize", json!({"protocolVersion": "2024-01-01"})),
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            unknown["result"]["protocolVersion"], MCP_VERSIONS[1],
            "fall back to the newest initialize-era version"
        );
    }

    #[test]
    fn mcp_rejects_unsupported_or_mismatched_versions() {
        let radar = Radar::new(1, None, false);
        let unsupported = handle_mcp(
            &radar,
            None,
            &request("tools/list", json!({"_meta": {VERSION_META: "1900-01-01"}})),
        )
        .unwrap()
        .unwrap();
        assert_eq!(unsupported["error"]["code"], -32022);
        assert_eq!(unsupported["error"]["data"]["supported"][0], MODERN);
        let mismatch = handle_mcp(
            &radar,
            Some("2025-06-18"),
            &request("tools/list", json!({"_meta": {VERSION_META: MODERN}})),
        );
        assert!(matches!(mismatch, Err((StatusCode::BAD_REQUEST, _))));
    }

    #[test]
    fn mcp_tools_list_and_call_return_structured_results() {
        let radar = Radar::new(1, None, false);
        radar.set_health("hyperliquid", true, "ok");
        let list = handle_mcp(&radar, None, &request("tools/list", json!({})))
            .unwrap()
            .unwrap();
        let names: Vec<_> = list["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_owned())
            .collect();
        assert!(
            names.contains(&"list_strategies".to_owned())
                && names.contains(&"radar_status".to_owned())
                && names.contains(&"list_lsts".to_owned())
                && names.contains(&"find_stake_routes".to_owned())
                && names.contains(&"paper_trades".to_owned())
                && names.contains(&"record_paper_fill".to_owned())
                && names.contains(&"record_paper_funding".to_owned())
        );
        let status = handle_mcp(
            &radar,
            None,
            &request(
                "tools/call",
                json!({"name": "radar_status", "arguments": {}}),
            ),
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            status["result"]["structuredContent"]["venues"][0]["venue"],
            "hyperliquid"
        );
        assert_eq!(status["result"]["isError"], false);
        let missing = handle_mcp(
            &radar,
            None,
            &request(
                "tools/call",
                json!({"name": "get_strategy", "arguments": {"id": "nope"}}),
            ),
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            missing["result"]["isError"], true,
            "tool errors are results, not protocol errors"
        );
        assert!(
            handle_mcp(
                &radar,
                None,
                &json!({"jsonrpc": "2.0", "method": "notifications/initialized"})
            )
            .unwrap()
            .is_none(),
            "notifications get 202"
        );
    }

    fn carry_snapshot(books: Vec<VenueBook>, sol_usd: Option<f64>) -> StrategySnapshot {
        StrategySnapshot {
            id: "carry:JitoSOL".to_owned(),
            name: "JitoSOL carry".to_owned(),
            kind: crate::strategy::StrategyKind::Carry,
            apy_pct: Some(7.0),
            edge_bps: None,
            capacity_usd: Some(1_500.0),
            status: "ok".to_owned(),
            inputs: json!({"venue_books": books, "sol_usd": sol_usd, "capacity_sol": 10.0}),
            risks: vec![],
            updated_at_unix_ms: 1,
        }
    }

    fn venue_book(size: f64) -> VenueBook {
        use crate::lst_venues::{RouteKind, Side, VenueRoute};
        let rate = 1.25;
        let routes = vec![
            VenueRoute {
                venue: "stake_pool".into(),
                kind: RouteKind::Deposit,
                side: Side::Enter,
                size_sol: size,
                received: size / rate * 0.999,
                wait_secs: 0.0,
            },
            VenueRoute {
                venue: "orca:pool".into(),
                kind: RouteKind::Dex,
                side: Side::Exit,
                size_sol: size,
                received: size * 0.998,
                wait_secs: 0.0,
            },
        ];
        lst_venues::book("JitoSOL", size, rate, routes)
    }

    fn stake_pool_profile(vote: &str) -> crate::stake_pools::PoolProfile {
        crate::stake_pools::PoolProfile {
            lst: "JitoSOL".to_owned(),
            mint: "mint".to_owned(),
            program: "program".to_owned(),
            pool: "pool".to_owned(),
            tvl_sol: 1_250.0,
            last_update_epoch: 1,
            current_epoch: 1,
            deposit: crate::stake_pools::DepositTerms {
                total_lamports: 1_250_000_000_000,
                pool_token_supply: 1_000_000_000_000,
                stake_deposit_fee: crate::lst_carry::Fee {
                    denominator: 0,
                    numerator: 0,
                },
                sol_deposit_fee: crate::lst_carry::Fee {
                    denominator: 0,
                    numerator: 0,
                },
                stake_referral_fee: 0,
                public: true,
            },
            delegation: json!({"validators": 1, "top1_share": 1.0}),
            accepts_stake_from: vec![vote.to_owned()],
            updated_at_unix_ms: 1,
        }
    }

    #[test]
    fn stake_pool_queries_validate_and_quote_the_profile_snapshot() {
        let radar = Radar::new(1, None, false);
        let vote = solana_sdk::pubkey::Pubkey::new_unique().to_string();
        radar.set_dataset(
            "lst_pool:JitoSOL",
            serde_json::to_value(stake_pool_profile(&vote)).unwrap(),
        );
        let listed = lsts_answer(&radar).unwrap();
        assert_eq!(listed["count"], 1);
        assert_eq!(listed["lsts"][0]["delegation"]["top1_share"], 1.0);
        assert!(listed["lsts"][0].get("accepts_stake_from").is_none());

        let routes = stake_routes_answer(&radar, &vote, 10.0).unwrap();
        assert_eq!(routes["routes"][0]["lst"], "JitoSOL");
        assert_eq!(routes["routes"][0]["sol_value"], 10.0);
        assert!(stake_routes_answer(&radar, "bad vote", 10.0).is_err());
        assert!(stake_routes_answer(&radar, &vote, f64::NAN).is_err());
    }

    #[test]
    fn venues_answer_picks_the_next_tested_size_and_converts_usd() {
        let snapshot = carry_snapshot(vec![venue_book(10.0), venue_book(100.0)], Some(150.0));
        let by_sol = venue_answer(&snapshot, Some(40.0), None).unwrap();
        assert_eq!(
            by_sol["book"]["size_sol"], 100.0,
            "40 SOL is served from the 100 SOL book: {by_sol}"
        );
        // $1,200 at $150/SOL = 8 SOL -> the 10 SOL book.
        let by_usd = venue_answer(&snapshot, None, Some(1_200.0)).unwrap();
        assert_eq!(by_usd["requested_size_sol"], 8.0);
        assert_eq!(by_usd["book"]["size_sol"], 10.0);
        assert_eq!(
            by_usd["book"]["enter"][0]["venue"], "stake_pool",
            "books round-trip through the snapshot inputs"
        );
    }

    #[test]
    fn mcp_serves_the_venue_finder_and_dry_runs() {
        let radar = Radar::new(1, None, false);
        radar.set_strategy(carry_snapshot(
            vec![venue_book(10.0), venue_book(100.0)],
            Some(150.0),
        ));
        let call = |name: &str, arguments: Value| {
            handle_mcp(
                &radar,
                None,
                &request("tools/call", json!({"name": name, "arguments": arguments})),
            )
            .unwrap()
            .unwrap()["result"]
                .clone()
        };
        let listed = call("find_venues", json!({}));
        assert_eq!(listed["structuredContent"]["assets"][0]["asset"], "JitoSOL");
        let sized = call(
            "find_venues",
            json!({"asset": "JitoSOL", "size_usd": 1_200.0}),
        );
        assert_eq!(
            sized["structuredContent"]["book"]["size_sol"], 10.0,
            "same answer as GET /v1/venues"
        );
        let unknown = call("find_venues", json!({"asset": "nope"}));
        assert_eq!(unknown["isError"], true);

        let vote = solana_sdk::pubkey::Pubkey::new_unique().to_string();
        radar.set_dataset(
            "lst_pool:JitoSOL",
            serde_json::to_value(stake_pool_profile(&vote)).unwrap(),
        );
        let lsts = call("list_lsts", json!({}));
        assert_eq!(lsts["structuredContent"]["lsts"][0]["lst"], "JitoSOL");
        let stake_routes = call(
            "find_stake_routes",
            json!({"vote": vote, "account_sol": 10.0}),
        );
        assert_eq!(
            stake_routes["structuredContent"]["routes"][0]["lst"],
            "JitoSOL"
        );

        for n in 0..3 {
            radar.record_dry_run(
                if n == 1 { "solana" } else { "robinhood_chain" },
                json!({"n": n}),
            );
        }
        let all = call("recent_dry_runs", json!({}));
        let order: Vec<_> = all["structuredContent"]["dry_runs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["record"]["n"].clone())
            .collect();
        assert_eq!(order, [json!(2), json!(1), json!(0)], "newest first");
        let rh = call(
            "recent_dry_runs",
            json!({"chain": "robinhood_chain", "limit": 1}),
        );
        let runs = rh["structuredContent"]["dry_runs"].as_array().unwrap();
        assert_eq!(
            (
                runs.len(),
                runs[0]["chain"].as_str(),
                runs[0]["record"]["n"].as_i64()
            ),
            (1, Some("robinhood_chain"), Some(2))
        );
        assert!(all["structuredContent"]["note"]
            .as_str()
            .unwrap()
            .contains("nothing was signed or sent"));
    }

    #[test]
    fn venues_answer_reports_missing_inputs_instead_of_guessing() {
        let no_price = carry_snapshot(vec![venue_book(10.0)], None);
        assert_eq!(
            venue_answer(&no_price, None, Some(100.0)).unwrap_err().0,
            StatusCode::SERVICE_UNAVAILABLE
        );
        assert_eq!(
            venue_answer(&no_price, Some(-1.0), None).unwrap_err().0,
            StatusCode::BAD_REQUEST
        );
        let no_books = carry_snapshot(vec![], Some(150.0));
        assert_eq!(
            venue_answer(&no_books, Some(1.0), None).unwrap_err().0,
            StatusCode::NOT_FOUND
        );
    }

    #[test]
    fn venue_summary_lists_sizes_and_capacity() {
        let summary = venue_summary(&carry_snapshot(
            vec![venue_book(10.0), venue_book(100.0)],
            Some(150.0),
        ));
        assert_eq!(summary["asset"], "JitoSOL");
        assert_eq!(summary["sizes_sol"], json!([10.0, 100.0]));
        assert_eq!(summary["capacity_usd"], 1_500.0);
    }
    #[tokio::test]
    async fn mcp_only_keys_cannot_discover_or_call_paper_mutations() {
        let radar = Radar::new(1, None, false);
        let auth = Some(Arc::new(auth_with("secret", &[Scope::Mcp], 10)));
        let request = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"record_paper_fill","arguments":{}}});
        let response = mcp_gateway(
            radar.clone(),
            None,
            auth.clone(),
            bearer("secret"),
            request.to_string().into(),
        )
        .await;
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        let request = json!({"jsonrpc":"2.0","id":2,"method":"tools/list"});
        let response = mcp_gateway(
            radar,
            None,
            auth,
            bearer("secret"),
            request.to_string().into(),
        )
        .await;
        let bytes = axum::body::to_bytes(response.into_body(), 100_000)
            .await
            .unwrap();
        let body: Value = serde_json::from_slice(&bytes).unwrap();
        assert!(body["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .all(|tool| !matches!(
                tool["name"].as_str(),
                Some("record_paper_fill" | "record_paper_funding")
            )));
    }
}
