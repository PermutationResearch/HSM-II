//! Dashboard and JSON API (`/api` for the dashboard, versioned `/v1` for
//! integrators), a live SSE stream and MCP endpoint. The paper routes only
//! append simulated fill/funding records; no route submits a venue order. With
//! API keys configured, paper writes require the `paper` scope.

use crate::{
    api::{self, Auth, Guard, Scope},
    radar::{Radar, Signal},
    report,
};
use anyhow::{ensure, Context, Result};
use axum::{
    body::Body,
    extract::{Path, Query, RawQuery, State},
    http::{header, HeaderMap, HeaderValue},
    response::{
        sse::{Event, KeepAlive, Sse},
        Html, IntoResponse, Response,
    },
    routing::{get, post},
    Json, Router,
};
use futures_util::stream::{self, Stream};
use serde::Deserialize;
use serde_json::json;
use std::{convert::Infallible, net::SocketAddr, sync::Arc, time::Duration};
use tokio::sync::broadcast::error::RecvError;

const DASHBOARD: &str = include_str!("dashboard.html");
const GEIST_SANS: &[u8] = include_bytes!("../assets/fonts/geist-sans-variable.woff2");
const GEIST_MONO: &[u8] = include_bytes!("../assets/fonts/geist-mono-variable.woff2");
const GEIST_PIXEL_CIRCLE: &[u8] = include_bytes!("../assets/fonts/geist-pixel-circle.woff2");

pub const DISCLAIMER: &str = "Read-only research signals. Nothing here is an order, a fill, or advice. \
Only routes labelled `atomic` can be enforced by a same-transaction profit guard; \
`prefunded_two_leg` routes carry leg risk and `basis_hedge` routes are hedged basis trades, not arbitrage.";

pub async fn serve(
    radar: Arc<Radar>,
    addr: SocketAddr,
    auth: Option<Arc<Auth>>,
    upstream: Option<Arc<crate::gateway::Upstream>>,
) -> Result<()> {
    serve_with_builder(radar, addr, auth, upstream, None).await
}

pub async fn serve_with_builder(
    radar: Arc<Radar>,
    addr: SocketAddr,
    auth: Option<Arc<Auth>>,
    upstream: Option<Arc<crate::gateway::Upstream>>,
    lst_builder: Option<Arc<crate::lst_wallet::Builder>>,
) -> Result<()> {
    ensure!(
        addr.ip().is_loopback() || auth.is_some(),
        "refusing to bind {addr} without API keys: pass --api-keys <file> (create keys with the api-key command) or configure [access]"
    );
    let app = router_with_builder(radar, auth, upstream, lst_builder);
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .with_context(|| format!("binding {addr}"))?;
    eprintln!("radar dashboard on http://{addr}/");
    axum::serve(listener, app).await.context("HTTP server")
}

pub fn router(radar: Arc<Radar>, auth: Option<Arc<Auth>>) -> Router {
    router_with(radar, auth, None)
}

/// The full router; `upstream` adds the Robinhood Chain service behind `/mcp`
/// and `/v1/chain/*` (see `gateway.rs`).
pub fn router_with(
    radar: Arc<Radar>,
    auth: Option<Arc<Auth>>,
    upstream: Option<Arc<crate::gateway::Upstream>>,
) -> Router {
    router_with_builder(radar, auth, upstream, None)
}

pub fn router_with_builder(
    radar: Arc<Radar>,
    auth: Option<Arc<Auth>>,
    upstream: Option<Arc<crate::gateway::Upstream>>,
    lst_builder: Option<Arc<crate::lst_wallet::Builder>>,
) -> Router {
    let chain_upstream = upstream.clone();
    let guarded = |scope| {
        axum::middleware::from_fn_with_state(
            Guard {
                auth: auth.clone(),
                scope,
            },
            api::guard,
        )
    };
    let read = Router::new()
        .route("/api/status", get(status))
        .route("/api/signals", get(signals))
        .route("/api/report", get(report_today))
        .route("/api/strategies", get(strategies))
        .route("/v1/status", get(status))
        .route("/v1/history/phoenix", get(crate::phoenix_history::endpoint))
        .route("/v1/signals", get(signals))
        .route("/v1/report", get(report_today))
        .route("/v1/strategies", get(api::v1_strategies))
        .route("/v1/strategies/:id", get(api::v1_strategy))
        .route("/v1/lsts", get(api::v1_lsts))
        .route("/v1/stake-routes", get(api::v1_stake_routes))
        .route("/v1/venues", get(api::v1_venues))
        .route("/v1/dry-runs", get(api::v1_dry_runs))
        .route("/v1/paper/trades", get(api::v1_paper_trades))
        .route(
            "/v1/lst-routes/build",
            post(
                move |State(radar): State<Arc<Radar>>,
                      Json(request): Json<crate::lst_wallet::BuildRequest>| {
                    api::build_lst_transaction(lst_builder.clone(), radar, request)
                },
            ),
        )
        .route(
            "/v1/chain/*path",
            get(move |Path(path): Path<String>, RawQuery(query): RawQuery| {
                api::chain_api(chain_upstream.clone(), path, query)
            }),
        )
        .route_layer(guarded(Scope::Read));
    let paper = Router::new()
        .route("/v1/paper/fills", post(api::record_paper_fill))
        .route("/v1/paper/funding", post(api::record_paper_funding))
        .route_layer(guarded(Scope::Paper));
    let stream = Router::new()
        .route("/api/stream", get(stream_signals))
        .route("/v1/stream", get(stream_signals))
        .route_layer(guarded(Scope::Stream));
    let mcp_auth = auth.clone();
    let mcp = Router::new()
        .route(
            "/mcp",
            post(
                move |State(radar): State<Arc<Radar>>,
                      headers: HeaderMap,
                      body: axum::body::Bytes| {
                    api::mcp_gateway(radar, upstream.clone(), mcp_auth.clone(), headers, body)
                },
            ),
        )
        .route_layer(guarded(Scope::Mcp));
    // Stake-for-access sign-in is public: the signature and the on-chain stake are the credential.
    let access = auth.as_ref().and_then(|auth| auth.access().cloned());
    let challenge_access = access.clone();
    let key_access = access;
    Router::new()
        .route(
            "/v1/access/challenge",
            post(move |Json(request): Json<api::ChallengeRequest>| {
                api::access_challenge(challenge_access.clone(), request)
            }),
        )
        .route(
            "/v1/access/key",
            post(move |Json(request): Json<api::KeyRequest>| {
                api::access_key(key_access.clone(), request)
            }),
        )
        .route("/", get(|| async { Html(DASHBOARD) }))
        .route(
            "/assets/fonts/geist-sans-variable.woff2",
            get(|| async { font_response(GEIST_SANS) }),
        )
        .route(
            "/assets/fonts/geist-mono-variable.woff2",
            get(|| async { font_response(GEIST_MONO) }),
        )
        .route(
            "/assets/fonts/geist-pixel-circle.woff2",
            get(|| async { font_response(GEIST_PIXEL_CIRCLE) }),
        )
        .route("/v1/openapi.json", get(api::openapi))
        .merge(read)
        .merge(paper)
        .merge(stream)
        .merge(mcp)
        .with_state(radar)
}

fn font_response(font: &'static [u8]) -> Response {
    let mut response = Body::from(font).into_response();
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static("font/woff2"));
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=86400"),
    );
    response
}

async fn status(State(radar): State<Arc<Radar>>) -> impl IntoResponse {
    Json(json!({
        "mode": "read_only",
        "started_at_unix_ms": radar.started_at_unix_ms(),
        "signals_published": radar.published_count(),
        "recording_to": radar.record_dir().map(|dir| dir.display().to_string()),
        "venues": radar.health(),
        "disclaimer": DISCLAIMER,
    }))
}

#[derive(Deserialize)]
struct SignalQuery {
    limit: Option<usize>,
    lane: Option<String>,
}

async fn signals(
    State(radar): State<Arc<Radar>>,
    Query(query): Query<SignalQuery>,
) -> impl IntoResponse {
    let limit = query.limit.unwrap_or(200).min(5_000);
    Json(radar.recent(limit, query.lane.as_deref()))
}

async fn strategies(State(radar): State<Arc<Radar>>) -> impl IntoResponse {
    Json(radar.strategies())
}

async fn report_today(State(radar): State<Arc<Radar>>) -> impl IntoResponse {
    let signals: Vec<Signal> = radar.recent(usize::MAX, None).into_iter().rev().collect();
    Json(report::summarize(&signals, None))
}

async fn stream_signals(
    State(radar): State<Arc<Radar>>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let receiver = radar.subscribe();
    let signals = stream::unfold(receiver, |mut receiver| async move {
        let event = match receiver.recv().await {
            Ok(signal) => Event::default()
                .event("signal")
                .json_data(&signal)
                .unwrap_or_else(|_| Event::default().comment("unserializable signal")),
            // A slow client missed some signals; tell it and keep streaming.
            Err(RecvError::Lagged(skipped)) => {
                Event::default().event("lagged").data(skipped.to_string())
            }
            Err(RecvError::Closed) => return None,
        };
        Some((Ok(event), receiver))
    });
    // Strategy snapshots change continuously; push the whole board periodically.
    let ticker = tokio::time::interval(Duration::from_secs(5));
    let strategies = stream::unfold((ticker, radar), |(mut ticker, radar)| async move {
        ticker.tick().await;
        let event = Event::default()
            .event("strategies")
            .json_data(radar.strategies())
            .unwrap_or_else(|_| Event::default().comment("unserializable strategies"));
        Some((Ok(event), (ticker, radar)))
    });
    Sse::new(stream::select(signals, strategies))
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::radar::Settlement;

    #[tokio::test]
    async fn api_serves_status_and_recent_signals_over_http() {
        let radar = Radar::new(8, None, false);
        radar.set_health("hyperliquid", true, "book fresh");
        radar.publish(Signal {
            observed_at_unix_ms: 1,
            lane: "stocks".to_owned(),
            market: "AAPL".to_owned(),
            route_key: "k".to_owned(),
            buy_venue: "rh".to_owned(),
            sell_venue: "hl".to_owned(),
            settlement: Settlement::BasisHedge,
            base_size: "1".to_owned(),
            quote_symbol: "USD".to_owned(),
            buy_cost_quote: "1".to_owned(),
            sell_proceeds_quote: "2".to_owned(),
            gross_edge_quote: "1".to_owned(),
            gross_edge_bps: "10000".to_owned(),
            net_edge_quote: None,
            status: "indicative".to_owned(),
            max_data_age_ms: None,
            agent_assessment: None,
            detail: serde_json::Value::Null,
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(std::future::IntoFuture::into_future(axum::serve(
            listener,
            router(radar, None),
        )));

        let client = reqwest::Client::new();
        let status: serde_json::Value = client
            .get(format!("http://{addr}/api/status"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(status["mode"], "read_only");
        assert_eq!(status["signals_published"], 1);
        assert_eq!(status["venues"][0]["venue"], "hyperliquid");

        let signals: Vec<Signal> = client
            .get(format!("http://{addr}/api/signals?lane=stocks"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(signals.len(), 1);
        assert_eq!(signals[0].settlement, Settlement::BasisHedge);

        let page = client
            .get(format!("http://{addr}/"))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        assert!(
            page.contains("/v1/stream"),
            "dashboard subscribes to the SSE stream"
        );
        assert!(
            page.contains("/v1/strategies"),
            "dashboard shows the strategy board"
        );
        assert!(
            page.contains("id=\"wallet-signin\""),
            "dashboard includes wallet sign-in"
        );
        server.abort();
    }

    #[tokio::test]
    async fn stake_pool_endpoints_serve_profiles_and_validator_routes() {
        let radar = Radar::new(1, None, false);
        let vote = solana_sdk::pubkey::Pubkey::new_unique().to_string();
        radar.set_dataset(
            "lst_pool:JitoSOL",
            serde_json::to_value(crate::stake_pools::PoolProfile {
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
                delegation: serde_json::json!({"validators": 1, "top1_share": 1.0}),
                accepts_stake_from: vec![vote.clone()],
                updated_at_unix_ms: 1,
            })
            .unwrap(),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(std::future::IntoFuture::into_future(axum::serve(
            listener,
            router(radar, None),
        )));
        let client = reqwest::Client::new();

        let lsts: serde_json::Value = client
            .get(format!("http://{addr}/v1/lsts"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(lsts["count"], 1);
        assert_eq!(lsts["lsts"][0]["lst"], "JitoSOL");
        assert!(lsts["lsts"][0].get("accepts_stake_from").is_none());

        let routes: serde_json::Value = client
            .get(format!(
                "http://{addr}/v1/stake-routes?vote={vote}&account_sol=10"
            ))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(routes["routes"][0]["lst"], "JitoSOL");
        assert_eq!(routes["routes"][0]["sol_value"], 10.0);
        let invalid = client
            .get(format!(
                "http://{addr}/v1/stake-routes?vote=bad&account_sol=10"
            ))
            .send()
            .await
            .unwrap();
        assert_eq!(invalid.status(), 400);
        server.abort();
    }

    #[tokio::test]
    async fn wallet_transaction_builder_is_explicitly_unavailable_without_rpc_config() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(std::future::IntoFuture::into_future(axum::serve(
            listener,
            router(Radar::new(1, None, false), None),
        )));
        let response = reqwest::Client::new()
            .post(format!("http://{addr}/v1/lst-routes/build"))
            .json(&serde_json::json!({
                "lst": "JitoSOL",
                "direction": "premium",
                "dex_pool": "pool",
                "sol_in_lamports": 1_000_000_000_u64,
                "min_profit_lamports": 1_000_u64,
                "owner": solana_sdk::pubkey::Pubkey::new_unique().to_string()
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 503);
        server.abort();
    }

    #[tokio::test]
    async fn strategies_endpoint_returns_every_reported_snapshot() {
        let radar = Radar::new(1, None, false);
        radar.set_strategy(crate::strategy::StrategySnapshot {
            id: "carry:jitosol".to_owned(),
            name: "JitoSOL delta-neutral".to_owned(),
            kind: crate::strategy::StrategyKind::Carry,
            apy_pct: Some(8.3),
            edge_bps: None,
            capacity_usd: None,
            status: "live".to_owned(),
            inputs: serde_json::Value::Null,
            risks: vec!["funding can flip".to_owned()],
            updated_at_unix_ms: 1,
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(std::future::IntoFuture::into_future(axum::serve(
            listener,
            router(radar, None),
        )));
        let list: serde_json::Value = reqwest::get(format!("http://{addr}/api/strategies"))
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(list[0]["id"], "carry:jitosol");
        assert_eq!(list[0]["kind"], "carry");
        assert_eq!(list[0]["apy_pct"], 8.3);
        server.abort();
    }

    /// A stake reader that answers whatever the test last stored.
    fn fixed_stake(
        stake: Arc<std::sync::Mutex<alloy_primitives::U256>>,
    ) -> crate::access::StakeReader {
        Arc::new(move |_| {
            let value = *stake.lock().unwrap();
            Box::pin(std::future::ready(Ok(value)))
        })
    }

    #[tokio::test]
    async fn staked_wallets_sign_in_for_a_tiered_key_that_follows_their_stake() {
        use crate::access::{test_wallet::sign, Access, AccessConfig, TierConfig};
        use alloy_primitives::{Address, U256};
        let stake = Arc::new(std::sync::Mutex::new(U256::ZERO));
        let reader_stake = stake.clone();
        let access = Access::new(
            AccessConfig {
                rpc_url: "http://unused".to_owned(),
                chain_id: 4663,
                staking_contract: format!("{}", Address::repeat_byte(0x5a)),
                token_decimals: 18,
                domain: "arb-radar".to_owned(),
                recheck_secs: 1,
                challenge_ttl_secs: 60,
                keys_path: None,
                tiers: vec![
                    TierConfig {
                        name: "basic".to_owned(),
                        min_stake: "1000".to_owned(),
                        scopes: vec![Scope::Read],
                        requests_per_minute: 60,
                    },
                    TierConfig {
                        name: "pro".to_owned(),
                        min_stake: "10000".to_owned(),
                        scopes: vec![Scope::Read, Scope::Mcp],
                        requests_per_minute: 600,
                    },
                ],
            },
            fixed_stake(reader_stake),
        )
        .unwrap();
        let auth = Auth::new(None, Some(access)).unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(std::future::IntoFuture::into_future(axum::serve(
            listener,
            router(Radar::new(1, None, false), Some(auth)),
        )));
        let client = reqwest::Client::new();
        let tokens = |n: u64| U256::from(n) * U256::from(10_u64).pow(U256::from(18));
        let (wallet, _) = sign("probe");
        let sign_in = || async {
            let challenge: serde_json::Value = client
                .post(format!("http://{addr}/v1/access/challenge"))
                .json(&json!({"address": wallet.to_string()}))
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            assert_eq!(
                challenge["tiers"][0]["name"], "basic",
                "tiers are published with the challenge"
            );
            let (_, signature) = sign(challenge["message"].as_str().unwrap());
            client
                .post(format!("http://{addr}/v1/access/key"))
                .json(&json!({"address": wallet.to_string(), "signature": signature}))
                .send()
                .await
                .unwrap()
        };
        let get = |path: &str, token: &str| {
            client
                .get(format!("http://{addr}{path}"))
                .bearer_auth(token.to_owned())
                .send()
        };
        let mcp = |token: &str| {
            client
                .post(format!("http://{addr}/mcp"))
                .bearer_auth(token.to_owned())
                .json(&json!({"jsonrpc": "2.0", "id": 1, "method": "ping"}))
                .send()
        };

        assert_eq!(sign_in().await.status(), 403, "no stake, no key");

        *stake.lock().unwrap() = tokens(2_000);
        let issued: serde_json::Value = sign_in().await.json().await.unwrap();
        assert_eq!(issued["tier"]["name"], "basic");
        let token = issued["token"].as_str().unwrap().to_owned();
        assert_eq!(get("/v1/strategies", &token).await.unwrap().status(), 200);
        assert_eq!(
            mcp(&token).await.unwrap().status(),
            403,
            "basic has no MCP scope"
        );

        // Staking more upgrades the same key once the recheck window passes.
        *stake.lock().unwrap() = tokens(10_000);
        tokio::time::sleep(std::time::Duration::from_millis(1_100)).await;
        assert_eq!(mcp(&token).await.unwrap().status(), 200);

        // Unstaking (immediate in the contract) ends access after the window.
        *stake.lock().unwrap() = U256::ZERO;
        tokio::time::sleep(std::time::Duration::from_millis(1_100)).await;
        let denied = get("/v1/strategies", &token).await.unwrap();
        assert_eq!(denied.status(), 403);
        assert!(denied
            .text()
            .await
            .unwrap()
            .contains("below the lowest tier"));
        assert_eq!(
            get("/v1/strategies", "arbw_forged").await.unwrap().status(),
            401
        );
        server.abort();
    }

    /// A stand-in for the Robinhood Chain service: one MCP tool and one API route.
    async fn fake_upstream() -> std::net::SocketAddr {
        let app = Router::new()
            .route(
                "/mcp",
                post(|Json(request): Json<serde_json::Value>| async move {
                    let result = match request["method"].as_str() {
                        Some("tools/list") => json!({"tools": [
                            {"name": "get_tape", "description": "Latest swaps", "inputSchema": {"type": "object"}},
                            {"name": "radar_status", "description": "an upstream tool clashing with a local name", "inputSchema": {"type": "object"}},
                        ]}),
                        Some("tools/call") => json!({
                            "content": [{"type": "text", "text": "{}"}],
                            "structuredContent": {"forwarded": request["params"]["name"], "arguments": request["params"]["arguments"]},
                            "isError": false,
                        }),
                        _ => json!({}),
                    };
                    Json(json!({"jsonrpc": "2.0", "id": request["id"], "result": result}))
                }),
            )
            .route("/api/stocks", get(|RawQuery(query): RawQuery| async move { Json(json!({"rows": [], "query": query})) }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(std::future::IntoFuture::into_future(axum::serve(
            listener, app,
        )));
        addr
    }

    #[tokio::test]
    async fn the_gateway_serves_both_services_through_one_mcp_and_api() {
        let upstream_addr = fake_upstream().await;
        let upstream = Arc::new(
            crate::gateway::Upstream::new(&crate::gateway::GatewayConfig {
                trenches_url: format!("http://{upstream_addr}"),
                ..Default::default()
            })
            .unwrap(),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(std::future::IntoFuture::into_future(axum::serve(
            listener,
            router_with(Radar::new(1, None, false), None, Some(upstream)),
        )));
        let client = reqwest::Client::new();
        let mcp = |method: &str, params: serde_json::Value| {
            client
                .post(format!("http://{addr}/mcp"))
                .json(&json!({"jsonrpc": "2.0", "id": 7, "method": method, "params": params}))
                .send()
        };
        let listed: serde_json::Value = mcp("tools/list", json!({}))
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let names: Vec<_> = listed["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_owned())
            .collect();
        assert!(
            names.contains(&"list_strategies".to_owned()) && names.contains(&"get_tape".to_owned()),
            "{names:?}"
        );
        assert_eq!(
            names.iter().filter(|n| *n == "radar_status").count(),
            1,
            "a clashing upstream name is not listed twice"
        );
        let tape = listed["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "get_tape")
            .unwrap();
        assert!(tape["description"]
            .as_str()
            .unwrap()
            .starts_with("[Robinhood Chain]"));

        let forwarded: serde_json::Value = mcp(
            "tools/call",
            json!({"name": "get_tape", "arguments": {"limit": 3}}),
        )
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
        assert_eq!(
            forwarded["result"]["structuredContent"]["forwarded"],
            "get_tape"
        );
        assert_eq!(
            forwarded["result"]["structuredContent"]["arguments"]["limit"],
            3
        );
        let local: serde_json::Value = mcp(
            "tools/call",
            json!({"name": "radar_status", "arguments": {}}),
        )
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
        assert_eq!(
            local["result"]["structuredContent"]["mode"], "read_only",
            "local tools win a clash"
        );

        let stocks = client
            .get(format!("http://{addr}/v1/chain/stocks?limit=5"))
            .send()
            .await
            .unwrap();
        assert_eq!(stocks.status(), 200);
        assert_eq!(
            stocks.json::<serde_json::Value>().await.unwrap()["query"],
            "limit=5"
        );
        for refused in ["account/me", "..%2F..%2Fetc"] {
            let status = client
                .get(format!("http://{addr}/v1/chain/{refused}"))
                .send()
                .await
                .unwrap()
                .status();
            assert_eq!(status, 400, "{refused}");
        }
        server.abort();
    }

    #[tokio::test]
    async fn an_unreachable_upstream_degrades_to_tool_errors() {
        let upstream = Arc::new(
            crate::gateway::Upstream::new(&crate::gateway::GatewayConfig {
                trenches_url: "http://127.0.0.1:9".to_owned(),
                timeout_ms: 2_000,
                ..Default::default()
            })
            .unwrap(),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(std::future::IntoFuture::into_future(axum::serve(
            listener,
            router_with(Radar::new(1, None, false), None, Some(upstream)),
        )));
        let client = reqwest::Client::new();
        let listed: serde_json::Value = client
            .post(format!("http://{addr}/mcp"))
            .json(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(
            listed["result"]["tools"]
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t["name"] == "list_strategies"),
            "local tools still listed"
        );
        let status = client
            .get(format!("http://{addr}/v1/chain/stocks"))
            .send()
            .await
            .unwrap()
            .status();
        assert_eq!(status, 502);
        server.abort();
    }

    #[tokio::test]
    async fn refuses_public_bind_without_api_keys() {
        let radar = Radar::new(1, None, false);
        let error = serve(radar, "0.0.0.0:0".parse().unwrap(), None, None)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("--api-keys"));
    }

    #[tokio::test]
    async fn keys_gate_every_data_route_by_scope_but_not_the_spec() {
        let (read_token, read_entry) = api::new_key("reader", &[Scope::Read], 600).unwrap();
        let (agent_token, agent_entry) = api::new_key("agent", &[Scope::Mcp], 600).unwrap();
        let (paper_token, paper_entry) = api::new_key("paper", &[Scope::Paper], 600).unwrap();
        let path = std::env::temp_dir().join(format!("server-keys-{}.toml", std::process::id()));
        std::fs::write(&path, format!("{read_entry}\n{agent_entry}\n{paper_entry}")).unwrap();
        let auth = Auth::load(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(std::future::IntoFuture::into_future(axum::serve(
            listener,
            router(Radar::new(1, None, false), Some(auth)),
        )));
        let client = reqwest::Client::new();
        let get = |path: &str, token: Option<&str>| {
            let mut request = client.get(format!("http://{addr}{path}"));
            if let Some(token) = token {
                request = request.bearer_auth(token);
            }
            request.send()
        };
        let post_fill = |token: &str| {
            client
                .post(format!("http://{addr}/v1/paper/fills"))
                .bearer_auth(token)
                .json(&json!({"event_id": "test-fill", "trade_id": "missing", "leg_id": "buy", "quantity_base": "0.1", "price_quote": "10"}))
                .send()
        };
        assert_eq!(get("/v1/strategies", None).await.unwrap().status(), 401);
        assert_eq!(get("/v1/paper/trades", None).await.unwrap().status(), 401);
        assert_eq!(
            get("/v1/paper/trades", Some(&read_token))
                .await
                .unwrap()
                .status(),
            200,
            "paper ledger reads use the read scope"
        );
        assert_eq!(
            post_fill(&read_token).await.unwrap().status(),
            403,
            "paper writes need the paper scope"
        );
        assert_eq!(
            post_fill(&paper_token).await.unwrap().status(),
            422,
            "paper scope reaches the fill handler (which rejects the unknown trade)"
        );
        assert_eq!(
            get("/v1/dry-runs", None).await.unwrap().status(),
            401,
            "dry-run results need the read scope"
        );
        assert_eq!(
            get("/v1/venues", None).await.unwrap().status(),
            401,
            "venue finder needs the read scope"
        );
        assert_eq!(
            get("/v1/venues", Some(&read_token)).await.unwrap().status(),
            200,
            "an empty board still lists assets"
        );
        assert_eq!(
            get("/api/status", None).await.unwrap().status(),
            401,
            "dashboard API is gated too"
        );
        assert_eq!(
            get("/v1/strategies", Some(&read_token))
                .await
                .unwrap()
                .status(),
            200
        );
        assert_eq!(
            get("/v1/stream", Some(&read_token)).await.unwrap().status(),
            403,
            "stream needs its own scope"
        );
        assert_eq!(
            get("/v1/openapi.json", None).await.unwrap().status(),
            200,
            "the spec is public"
        );
        let mcp = |token: &str| {
            client
                .post(format!("http://{addr}/mcp"))
                .bearer_auth(token)
                .json(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}))
                .send()
        };
        assert_eq!(mcp(&read_token).await.unwrap().status(), 403);
        let listed: serde_json::Value = mcp(&agent_token).await.unwrap().json().await.unwrap();
        assert!(listed["result"]["tools"].as_array().unwrap().len() >= 5);
        server.abort();
    }

    #[tokio::test]
    async fn every_documented_path_is_routed() {
        let spec: serde_json::Value = serde_json::from_str(api::OPENAPI).unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(std::future::IntoFuture::into_future(axum::serve(
            listener,
            router(Radar::new(1, None, false), None),
        )));
        let client = reqwest::Client::new();
        for (path, operations) in spec["paths"].as_object().unwrap() {
            let concrete = path.replace("{id}", "carry:JitoSOL");
            for method in operations.as_object().unwrap().keys() {
                if concrete == "/v1/stream" {
                    continue; // long-lived; covered by the SSE test
                }
                let request = match method.as_str() {
                    "get" => client.get(format!("http://{addr}{concrete}")),
                    "post" => client
                        .post(format!("http://{addr}{concrete}"))
                        .json(&json!({"jsonrpc": "2.0", "id": 1, "method": "ping"})),
                    other => panic!("unexpected method {other}"),
                };
                let status = request.send().await.unwrap().status();
                let known_missing = concrete.starts_with("/v1/strategies/");
                assert!(
                    status != 404 || known_missing,
                    "{method} {path} is documented but not routed"
                );
                assert_ne!(status, 405, "{method} {path} has the wrong method");
            }
        }
        server.abort();
    }
}
