//! Robinhood Chain stock-token lane.
//!
//! Compares size-aware prices for the same stock across:
//! - Uniswap v4 and v3 USDG pools on Robinhood Chain (quoted by Uniswap's quoters),
//! - Hyperliquid HIP-3 equity perps (default dex `xyz`, e.g. `xyz:AAPL`),
//! - Backpack equity perps (`AAPL.US_USDC_PERP`).
//!
//! Re-quotes are event-driven when `[stocks.ingest]` has a node WebSocket: pools
//! touched by on-chain logs are re-quoted (with their symbol's other pools, so a
//! symbol's quotes stay pinned to one block), with a slow full refresh as a
//! safety net. Without a live node subscription the lane polls every
//! `scan_interval_ms`, optionally sooner every N sequencer-feed blocks. See
//! `rh_ingest` for the sources and the scheduler.
//!
//! Pool↔pool routes on Robinhood Chain are `atomic` (both swaps can share one
//! transaction). Token↔perp and perp↔perp routes are `basis_hedge`: only
//! Robinhood's Authorised Participant can mint/redeem, so nothing forces the
//! token and a perp to converge on a trader's timeline.

use crate::{
    evm::{self, EvmRpc, PoolRef, Side},
    pool_health::{self, HealthLevel, HealthPolicy, HealthReport, PoolHealth},
    radar::{now_unix_ms, Radar, Settlement, Signal},
    rh_exec::{RhExecCandidate, RhExecDryRunConfig},
    rh_ingest::{
        self, FullReason, IngestConfig, IngestEvent, IngestMonitor, MarkOutcome, PoolTouched,
        Requote, RequoteScheduler, TrackedPool,
    },
    wal::Sequencer,
};
use alloy_primitives::{Address, U256};
use anyhow::{bail, ensure, Context, Result};
use rust_decimal::{prelude::ToPrimitive, Decimal};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::{BTreeSet, HashMap},
    str::FromStr,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::{mpsc, watch};

pub const LANE: &str = "rh_stocks";
const TOKEN_DECIMALS: u32 = 18;
/// Discovered pools whose 1-token mid is further than this from Robinhood's
/// reference token price are treated as dead or mispriced dust, not venues.
const REFERENCE_BAND: &str = "0.15";

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct StocksConfig {
    pub rpc_url: String,
    /// Minimum spacing between RPC requests. The public RPC starts returning 429 near 10/s.
    pub rpc_min_spacing_ms: u64,
    pub symbols: Vec<String>,
    /// Sizes in stock tokens. Perp legs hedge `size × currentMultiplier` shares.
    pub sizes: Vec<String>,
    pub scan_interval_ms: u64,
    pub max_pools_per_symbol: usize,
    pub rediscover_minutes: u64,
    pub include_v3: bool,
    /// HIP-3 dex name; empty disables Hyperliquid.
    pub hyperliquid_dex: String,
    pub hyperliquid_url: String,
    pub backpack_perps: bool,
    pub backpack_rest_url: String,
    pub assets_url: String,
    pub prices_url: String,
    pub min_gross_edge_bps: String,
    pub costs: StockCosts,
    /// Event-driven ingestion (`[stocks.ingest]`): sequencer feed + node WebSocket.
    pub ingest: IngestConfig,
    /// Simulates every atomic pool↔pool route through `PoolArbExecutor`
    /// (`[stocks.exec_dry_run]`, off by default). Never signs or sends.
    pub exec_dry_run: RhExecDryRunConfig,
}

/// Unknown costs stay `None` and make `net_edge_quote` unknown; they are never assumed zero.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct StockCosts {
    /// Gas for the Robinhood Chain leg(s) of one route, in USD.
    pub rh_gas_usd: Option<String>,
    pub hyperliquid_taker_fee_bps: Option<String>,
    pub backpack_taker_fee_bps: Option<String>,
}

impl Default for StocksConfig {
    fn default() -> Self {
        Self {
            rpc_url: std::env::var("ROBINHOOD_RPC_URL")
                .ok()
                .filter(|url| !url.trim().is_empty())
                .unwrap_or_else(|| "https://rpc.mainnet.chain.robinhood.com".to_owned()),
            rpc_min_spacing_ms: 250,
            symbols: ["AAPL", "NVDA", "TSLA", "SPY"].map(str::to_owned).to_vec(),
            sizes: ["1", "10"].map(str::to_owned).to_vec(),
            scan_interval_ms: 15_000,
            max_pools_per_symbol: 3,
            rediscover_minutes: 360,
            include_v3: true,
            hyperliquid_dex: "xyz".to_owned(),
            hyperliquid_url: "https://api.hyperliquid.xyz/info".to_owned(),
            backpack_perps: true,
            backpack_rest_url: "https://api.backpack.exchange".to_owned(),
            assets_url: "https://api.robinhood.com/rhj/assets".to_owned(),
            prices_url: "https://api.robinhood.com/rhj/prices".to_owned(),
            min_gross_edge_bps: "0".to_owned(),
            costs: StockCosts::default(),
            ingest: IngestConfig::default(),
            exec_dry_run: RhExecDryRunConfig::default(),
        }
    }
}

impl StocksConfig {
    fn validate(&self) -> Result<()> {
        ensure!(!self.symbols.is_empty(), "stocks.symbols must not be empty");
        ensure!(!self.sizes.is_empty(), "stocks.sizes must not be empty");
        ensure!(
            self.scan_interval_ms >= 1_000,
            "stocks.scan_interval_ms must be at least 1000"
        );
        ensure!(
            self.max_pools_per_symbol >= 1,
            "stocks.max_pools_per_symbol must be at least 1"
        );
        for size in &self.sizes {
            let value = Decimal::from_str(size).with_context(|| format!("stocks.sizes: {size}"))?;
            ensure!(value > Decimal::ZERO, "stocks.sizes must be positive");
            token_raw(value)
                .with_context(|| format!("stocks.sizes: {size} does not fit 18 decimals"))?;
        }
        Decimal::from_str(&self.min_gross_edge_bps).context("stocks.min_gross_edge_bps")?;
        self.ingest.validate()?;
        if self.exec_dry_run.enabled {
            self.exec_min_profit()?;
        }
        for (name, value) in [
            ("rh_gas_usd", &self.costs.rh_gas_usd),
            (
                "hyperliquid_taker_fee_bps",
                &self.costs.hyperliquid_taker_fee_bps,
            ),
            ("backpack_taker_fee_bps", &self.costs.backpack_taker_fee_bps),
        ] {
            if let Some(value) = value {
                let parsed =
                    Decimal::from_str(value).with_context(|| format!("stocks.costs.{name}"))?;
                ensure!(
                    parsed >= Decimal::ZERO,
                    "stocks.costs.{name} must not be negative"
                );
            }
        }
        Ok(())
    }
}

impl StocksConfig {
    /// The executor's `minProfit` in raw USDG: `exec_dry_run.min_profit_usdg`,
    /// else `costs.rh_gas_usd`. Never zero; an unknown cost is an error.
    fn exec_min_profit(&self) -> Result<u128> {
        let source = self
            .exec_dry_run
            .min_profit_usdg
            .as_deref()
            .or(self.costs.rh_gas_usd.as_deref())
            .context(
                "stocks.exec_dry_run needs min_profit_usdg or costs.rh_gas_usd; a zero minimum is refused",
            )?;
        let value = Decimal::from_str(source).context("stocks.exec_dry_run minimum profit")?;
        let raw = (value * Decimal::from(10_u64.pow(u32::from(evm::USDG_DECIMALS))))
            .ceil()
            .to_u128()
            .context("minimum profit does not fit u128")?;
        ensure!(
            raw > 0,
            "stocks.exec_dry_run minimum profit must be positive"
        );
        Ok(raw)
    }
}

/// One entry of Robinhood's official stock-token registry.
#[derive(Debug, Clone)]
pub struct StockAsset {
    pub symbol: String,
    pub token: Address,
    /// Shares represented by one token (corporate actions accrue here).
    pub multiplier: Decimal,
    /// A scheduled multiplier change makes share-denominated comparisons ambiguous.
    pub pending_multiplier: bool,
    pub active: bool,
}

pub fn parse_assets(value: &Value) -> Result<HashMap<String, StockAsset>> {
    let assets = value
        .get("assets")
        .and_then(Value::as_array)
        .context("/rhj/assets response has no assets array")?;
    let mut out = HashMap::new();
    for asset in assets {
        let Some(symbol) = asset.get("tokenSymbol").and_then(Value::as_str) else {
            continue;
        };
        let Some(deployment) =
            asset
                .get("deployments")
                .and_then(Value::as_array)
                .and_then(|deployments| {
                    deployments
                        .iter()
                        .find(|d| d.get("chainId").and_then(Value::as_u64) == Some(4663))
                })
        else {
            continue;
        };
        let decimals = asset.get("tokenDecimals").and_then(Value::as_u64);
        if decimals != Some(u64::from(TOKEN_DECIMALS)) {
            continue;
        }
        let token = Address::from_str(
            deployment
                .get("contractAddress")
                .and_then(Value::as_str)
                .unwrap_or_default(),
        )
        .with_context(|| format!("{symbol} contract address"))?;
        let multiplier = Decimal::from_str(
            asset
                .get("currentMultiplier")
                .and_then(Value::as_str)
                .unwrap_or_default(),
        )
        .with_context(|| format!("{symbol} currentMultiplier"))?;
        ensure!(
            multiplier > Decimal::ZERO,
            "{symbol} multiplier must be positive"
        );
        let pending = asset
            .get("pendingMultiplier")
            .and_then(Value::as_str)
            .is_some_and(|value| !value.trim().is_empty());
        let active = asset.get("status").and_then(Value::as_str) == Some("ASSET_STATUS_ACTIVE");
        // Duplicate symbols are ambiguous; refuse both rather than guess.
        if out.contains_key(symbol) {
            bail!("/rhj/assets lists {symbol} more than once");
        }
        out.insert(
            symbol.to_owned(),
            StockAsset {
                symbol: symbol.to_owned(),
                token,
                multiplier,
                pending_multiplier: pending,
                active,
            },
        );
    }
    Ok(out)
}

/// Price levels as (price, size) with the best level first.
#[derive(Debug, Clone, Default)]
pub struct PerpBook {
    pub bids: Vec<(Decimal, Decimal)>,
    pub asks: Vec<(Decimal, Decimal)>,
    /// Hourly funding rate as a fraction, when the venue reports it.
    pub funding_rate: Option<Decimal>,
}

impl PerpBook {
    /// USD notional to buy (`asks`) or sell (`bids`) `quantity` shares, walking levels.
    pub fn walk(&self, buy: bool, quantity: Decimal) -> Option<Decimal> {
        let levels = if buy { &self.asks } else { &self.bids };
        let mut remaining = quantity;
        let mut notional = Decimal::ZERO;
        for (price, size) in levels {
            if remaining <= Decimal::ZERO {
                break;
            }
            let take = remaining.min(*size);
            notional += take * price;
            remaining -= take;
        }
        (remaining <= Decimal::ZERO).then_some(notional)
    }
}

fn parse_levels(
    levels: &Value,
    price_key: &str,
    size_key: &str,
) -> Result<Vec<(Decimal, Decimal)>> {
    levels
        .as_array()
        .context("book side is not an array")?
        .iter()
        .map(|level| {
            let (price, size) = if level.is_array() {
                (level.get(0), level.get(1))
            } else {
                (level.get(price_key), level.get(size_key))
            };
            let price = Decimal::from_str(price.and_then(Value::as_str).unwrap_or_default())
                .context("level price")?;
            let size = Decimal::from_str(size.and_then(Value::as_str).unwrap_or_default())
                .context("level size")?;
            Ok((price, size))
        })
        .collect()
}

fn sorted(mut levels: Vec<(Decimal, Decimal)>, descending: bool) -> Vec<(Decimal, Decimal)> {
    levels.retain(|(price, size)| *price > Decimal::ZERO && *size > Decimal::ZERO);
    levels.sort_by(|a, b| {
        if descending {
            b.0.cmp(&a.0)
        } else {
            a.0.cmp(&b.0)
        }
    });
    levels
}

/// Hyperliquid `l2Book`: `{"levels": [[bids...], [asks...]]}` with `{px, sz}` levels.
pub fn parse_hyperliquid_book(value: &Value) -> Result<PerpBook> {
    let levels = value
        .get("levels")
        .and_then(Value::as_array)
        .context("l2Book without levels")?;
    ensure!(levels.len() == 2, "l2Book must have two sides");
    Ok(PerpBook {
        bids: sorted(parse_levels(&levels[0], "px", "sz")?, true),
        asks: sorted(parse_levels(&levels[1], "px", "sz")?, false),
        funding_rate: None,
    })
}

/// Backpack `/api/v1/depth`: `{"bids": [[px, sz]...], "asks": [[px, sz]...]}`, both ascending.
pub fn parse_backpack_book(value: &Value) -> Result<PerpBook> {
    Ok(PerpBook {
        bids: sorted(
            parse_levels(value.get("bids").context("depth without bids")?, "", "")?,
            true,
        ),
        asks: sorted(
            parse_levels(value.get("asks").context("depth without asks")?, "", "")?,
            false,
        ),
        funding_rate: None,
    })
}

/// One priced leg for a (symbol, size): what buying or selling it costs in USD.
#[derive(Debug, Clone)]
struct Leg {
    venue: String,
    is_perp: bool,
    buy_cost: Option<Decimal>,
    sell_proceeds: Option<Decimal>,
    taker_fee_bps: Option<Option<Decimal>>,
    detail: Value,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RouteEdge {
    pub buy_venue: String,
    pub sell_venue: String,
    pub settlement: Settlement,
    pub buy_cost: Decimal,
    pub sell_proceeds: Decimal,
    pub gross: Decimal,
    pub gross_bps: Decimal,
    /// Sum of configured taker fees on the perp legs; unknown if any used perp fee is unset.
    pub modeled_perp_fees: Option<Decimal>,
    /// Configured Robinhood Chain gas; zero for perp↔perp routes, unknown if a pool leg has no gas input.
    pub modeled_rh_gas: Option<Decimal>,
    pub net: Option<Decimal>,
}

/// Pairs every leg that can buy with every other leg that can sell.
fn evaluate(
    legs: &[Leg],
    gas_usd: Option<Decimal>,
    min_gross_bps: Decimal,
) -> Vec<(RouteEdge, Value)> {
    let mut edges = Vec::new();
    for buy in legs {
        let Some(buy_cost) = buy.buy_cost else {
            continue;
        };
        if buy_cost <= Decimal::ZERO {
            continue;
        }
        for sell in legs {
            if std::ptr::eq(buy, sell) {
                continue;
            }
            let Some(sell_proceeds) = sell.sell_proceeds else {
                continue;
            };
            let gross = sell_proceeds - buy_cost;
            if gross <= Decimal::ZERO {
                continue;
            }
            let gross_bps = (gross / buy_cost * Decimal::from(10_000)).round_dp(2);
            if gross_bps < min_gross_bps {
                continue;
            }
            let settlement = if !buy.is_perp && !sell.is_perp {
                Settlement::Atomic
            } else {
                Settlement::BasisHedge
            };
            // Perp taker fees are charged on the perp leg's notional.
            // `None` from any perp leg with an unknown fee makes the total unknown.
            let fees = [(buy, buy_cost), (sell, sell_proceeds)]
                .into_iter()
                .filter_map(|(leg, notional)| {
                    leg.taker_fee_bps
                        .map(|bps| bps.map(|bps| notional * bps / Decimal::from(10_000)))
                })
                .try_fold(Decimal::ZERO, |sum, fee| Some(sum + fee?));
            let rh_legs = u32::from(!buy.is_perp) + u32::from(!sell.is_perp);
            let gas = if rh_legs == 0 {
                Some(Decimal::ZERO)
            } else {
                gas_usd
            };
            let net = fees.zip(gas).map(|(fees, gas)| gross - fees - gas);
            edges.push((
                RouteEdge {
                    buy_venue: buy.venue.clone(),
                    sell_venue: sell.venue.clone(),
                    settlement,
                    buy_cost,
                    sell_proceeds,
                    gross,
                    gross_bps,
                    modeled_perp_fees: fees,
                    modeled_rh_gas: gas,
                    net,
                },
                json!({"buy_leg": buy.detail, "sell_leg": sell.detail}),
            ));
        }
    }
    edges
}

fn token_raw(size: Decimal) -> Result<u128> {
    let scaled = size * Decimal::from(10_u64.pow(TOKEN_DECIMALS.min(19)));
    ensure!(scaled.fract().is_zero(), "size has more than 18 decimals");
    scaled.to_u128().context("size overflows u128")
}

fn usdg_decimal(raw: U256) -> Option<Decimal> {
    let raw = i128::try_from(raw).ok()?;
    Some(Decimal::from_i128_with_scale(
        raw,
        u32::from(evm::USDG_DECIMALS),
    ))
}

struct SymbolPools {
    asset: StockAsset,
    pools: Vec<PoolRef>,
}

/// (symbol index, size index, pool index, side) → USDG amount.
type QuoteKey = (usize, usize, usize, Side);

/// Everything observed in one tick, shared by every route evaluation.
struct TickData {
    observed_at: u64,
    block: u64,
    quotes: HashMap<QuoteKey, Decimal>,
    hyperliquid: HashMap<String, PerpBook>,
    backpack: HashMap<String, PerpBook>,
    reference: HashMap<String, Value>,
    /// Quote request elapsed time, not source-market age.
    fetch_duration_ms: u64,
    /// `event` for a log-driven re-quote, otherwise the full-refresh reason.
    trigger: &'static str,
}

struct StockLane {
    config: StocksConfig,
    radar: Arc<Radar>,
    rpc: EvmRpc,
    http: reqwest::Client,
    usdg: Address,
    min_gross_bps: Decimal,
    gas_usd: Option<Decimal>,
    hyperliquid_fee_bps: Option<Decimal>,
    backpack_fee_bps: Option<Decimal>,
    sizes: Vec<Decimal>,
    universe: Vec<SymbolPools>,
    discovered_at: Option<Instant>,
    last_emitted: HashMap<String, (Decimal, Decimal)>,
    /// Tracked pool → index in `universe`.
    pool_owner: HashMap<TrackedPool, usize>,
    /// Leg venue label (`PoolRef::label`) → tracked pool, for attaching pool health.
    pool_by_label: HashMap<String, TrackedPool>,
    /// Liquidity-withdrawal tracking per tracked v4 pool (see `pool_health`).
    pool_health: HashMap<TrackedPool, PoolHealth>,
    /// Refreshed on full ticks, reused by event-driven ticks.
    hyperliquid_funding: HashMap<String, Decimal>,
    backpack_funding: HashMap<String, Decimal>,
    reference: HashMap<String, Value>,
    /// Queue into the `rh_exec` dry-run executor, when enabled.
    exec: Option<mpsc::Sender<RhExecCandidate>>,
}

fn quote_keys(pools_per_symbol: &[usize], sizes: usize) -> Vec<QuoteKey> {
    let mut keys = Vec::new();
    for (symbol, &pools) in pools_per_symbol.iter().enumerate() {
        for size in 0..sizes {
            keys.extend(
                (0..pools).flat_map(|pool| {
                    [Side::Buy, Side::Sell].map(|side| (symbol, size, pool, side))
                }),
            );
        }
    }
    keys
}

fn optional_decimal(value: Option<&str>) -> Result<Option<Decimal>> {
    Ok(value.map(Decimal::from_str).transpose()?)
}

pub async fn run(
    config: StocksConfig,
    radar: Arc<Radar>,
    sequencer: Option<Sequencer>,
    lines: Option<mpsc::Sender<String>>,
) -> Result<()> {
    config.validate()?;
    let ingest = config.ingest.clone();
    let mut lane = StockLane {
        rpc: EvmRpc::new(
            config.rpc_url.clone(),
            Duration::from_millis(config.rpc_min_spacing_ms),
        )?,
        http: reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .user_agent("perps-arb-scanner/0.1 (read-only)")
            .build()?,
        usdg: Address::from_str(evm::USDG)?,
        min_gross_bps: Decimal::from_str(&config.min_gross_edge_bps)?,
        gas_usd: optional_decimal(config.costs.rh_gas_usd.as_deref())?,
        hyperliquid_fee_bps: optional_decimal(config.costs.hyperliquid_taker_fee_bps.as_deref())?,
        backpack_fee_bps: optional_decimal(config.costs.backpack_taker_fee_bps.as_deref())?,
        sizes: config
            .sizes
            .iter()
            .map(|s| Decimal::from_str(s))
            .collect::<Result<_, _>>()?,
        universe: Vec::new(),
        discovered_at: None,
        last_emitted: HashMap::new(),
        pool_owner: HashMap::new(),
        pool_by_label: HashMap::new(),
        pool_health: HashMap::new(),
        hyperliquid_funding: HashMap::new(),
        backpack_funding: HashMap::new(),
        reference: HashMap::new(),
        exec: None,
        config,
        radar,
    };
    if lane.config.exec_dry_run.enabled {
        let queue = crate::rh_exec::spawn(
            lane.config.exec_dry_run.clone(),
            lane.config.exec_min_profit()?,
            lane.rpc.clone(),
            lane.radar.clone(),
            sequencer.clone(),
            lines.clone(),
        )
        .await
        .context("starting the Robinhood Chain dry-run executor")?;
        eprintln!(
            "Robinhood Chain dry-run executor on: simulates PoolArbExecutor, never signs or sends"
        );
        lane.exec = Some(queue);
    }
    let feed_url = ingest.feed_url().map(str::to_owned);
    let node_url = ingest.node_ws_url().map(str::to_owned);
    // The lane keeps `event_tx` alive, so `events.recv()` never reports closure.
    let (event_tx, mut events) = mpsc::channel(8_192);
    let (pool_tx, pool_rx) = watch::channel(Vec::<TrackedPool>::new());
    if let Some(url) = &feed_url {
        tokio::spawn(rh_ingest::run_feed(url.clone(), event_tx.clone()));
    }
    if let Some(url) = &node_url {
        tokio::spawn(rh_ingest::run_node(url.clone(), pool_rx, event_tx.clone()));
    }
    let mut scheduler = RequoteScheduler::new(
        Duration::from_millis(ingest.debounce_ms),
        Duration::from_millis(ingest.full_refresh_ms),
        Duration::from_millis(lane.config.scan_interval_ms),
        if feed_url.is_some() {
            ingest.feed_trigger_every_blocks
        } else {
            0
        },
    );
    let mut monitor = IngestMonitor::new(lines, sequencer);
    let mut health = tokio::time::interval(Duration::from_secs(1));
    let mut last_summary = Instant::now();
    eprintln!(
        "Robinhood Chain stock lane started in read-only mode for {:?}; feed: {}, node WS: {}",
        lane.config.symbols,
        feed_url.as_deref().unwrap_or("off"),
        node_url.as_deref().unwrap_or("off (fixed polling)")
    );
    loop {
        let wake = tokio::time::Instant::from_std(scheduler.next_wakeup(Instant::now()));
        tokio::select! {
            Some(event) = events.recv() => {
                lane.on_ingest_event(event, &mut scheduler, &mut monitor);
                while let Ok(event) = events.try_recv() {
                    lane.on_ingest_event(event, &mut scheduler, &mut monitor);
                }
            }
            _ = tokio::time::sleep_until(wake) => {
                if let Some(requote) = scheduler.due(Instant::now()) {
                    lane.run_requote(requote, &mut scheduler, &mut monitor, &pool_tx).await;
                }
            }
            _ = health.tick() => {
                monitor.report_health(&lane.radar, feed_url.is_some(), node_url.is_some());
                if last_summary.elapsed() >= Duration::from_secs(30) {
                    eprintln!("{}", monitor.summary());
                    last_summary = Instant::now();
                }
            }
        }
    }
}

impl StockLane {
    fn on_ingest_event(
        &mut self,
        event: IngestEvent,
        scheduler: &mut RequoteScheduler,
        monitor: &mut IngestMonitor,
    ) {
        if let IngestEvent::Pool(touched) = &event {
            if self.pool_owner.contains_key(&touched.pool) {
                self.track_pool_health(touched);
            }
        }
        match &event {
            IngestEvent::Pool(touched) => {
                let symbol = self
                    .pool_owner
                    .get(&touched.pool)
                    .map(|&index| self.universe[index].asset.symbol.as_str());
                monitor.on_event(&event, symbol);
                if symbol.is_some() && scheduler.mark(touched) == MarkOutcome::AlreadyFresh {
                    monitor.on_already_fresh();
                }
            }
            IngestEvent::FeedBlock(_) => {
                monitor.on_event(&event, None);
                scheduler.feed_block();
            }
            IngestEvent::NodeStatus { connected, .. } => {
                monitor.on_event(&event, None);
                scheduler.set_node_live(*connected);
            }
            _ => monitor.on_event(&event, None),
        }
    }

    /// Feeds a tracked pool's liquidity numbers into its health tracker. A reorged
    /// log cannot be undone exactly, so it resets the tracker to `Unknown`.
    fn track_pool_health(&mut self, touched: &PoolTouched) {
        let health = self
            .pool_health
            .entry(touched.pool)
            .or_insert_with(|| PoolHealth::new(HealthPolicy::default()));
        if touched.removed {
            health.reset();
        } else if let Some(delta) = touched.liquidity_delta {
            health.on_modify(touched.block, delta);
        } else if let Some(liquidity) = touched.liquidity_after {
            health.on_swap(touched.block, liquidity);
        }
    }

    /// Health of the pool behind a leg's venue label, if it is a tracked pool.
    fn leg_health(&mut self, venue: &str, now_block: u64) -> Option<(String, HealthReport)> {
        let pool = self.pool_by_label.get(venue)?;
        let report = self.pool_health.get_mut(pool)?.assess(now_block);
        Some((venue.to_owned(), report))
    }

    fn tracked_pools(&self) -> Vec<TrackedPool> {
        let mut pools: Vec<TrackedPool> = self
            .universe
            .iter()
            .flat_map(|entry| entry.pools.iter().map(TrackedPool::from_ref))
            .collect();
        pools.sort();
        pools
    }

    fn symbol_pools(&self, symbols: &[usize]) -> Vec<TrackedPool> {
        symbols
            .iter()
            .flat_map(|&index| self.universe[index].pools.iter().map(TrackedPool::from_ref))
            .collect()
    }

    async fn run_requote(
        &mut self,
        requote: Requote,
        scheduler: &mut RequoteScheduler,
        monitor: &mut IngestMonitor,
        pool_tx: &watch::Sender<Vec<TrackedPool>>,
    ) {
        let started = Instant::now();
        let (symbols, trigger): (Vec<usize>, &'static str) = match requote.full {
            Some(reason) => {
                self.refresh_universe().await;
                self.pool_owner = self
                    .universe
                    .iter()
                    .enumerate()
                    .flat_map(|(index, entry)| {
                        entry
                            .pools
                            .iter()
                            .map(move |pool| (TrackedPool::from_ref(pool), index))
                    })
                    .collect();
                self.pool_by_label = self
                    .universe
                    .iter()
                    .flat_map(|entry| entry.pools.iter())
                    .map(|pool| (pool.label(), TrackedPool::from_ref(pool)))
                    .collect();
                let tracked = self.tracked_pools();
                // Resubscribes the node's log filters only when the set changed.
                pool_tx.send_if_modified(|current| replace_if_changed(current, tracked));
                ((0..self.universe.len()).collect(), reason.as_str())
            }
            None => {
                let symbols: BTreeSet<usize> = requote
                    .pools
                    .iter()
                    .filter_map(|(pool, _)| self.pool_owner.get(pool).copied())
                    .collect();
                (symbols.into_iter().collect(), "event")
            }
        };
        let quoted_block = if symbols.is_empty() {
            // Nothing to quote (no universe yet, or the pools were dropped by
            // rediscovery): count a full refresh as failed so it retries.
            requote.full.is_none().then_some(u64::MAX)
        } else {
            match self
                .observe(&symbols, requote.full.is_some(), trigger)
                .await
            {
                Ok(tick) => {
                    self.publish_routes(&tick, &symbols);
                    Some(tick.block)
                }
                Err(error) => {
                    eprintln!("stock lane {trigger} re-quote skipped: {error:#}");
                    None
                }
            }
        };
        let quoted_pools = self.symbol_pools(&symbols);
        let remarked = scheduler.completed(&requote, &quoted_pools, quoted_block, Instant::now());
        if self.universe.is_empty() {
            // Discovery failed: retry at the polling cadence, not every second.
            scheduler.defer(Instant::now() + Duration::from_millis(self.config.scan_interval_ms));
        }
        monitor.on_requote(
            &requote,
            quoted_block.is_some(),
            started.elapsed(),
            remarked,
        );
        if requote.full == Some(FullReason::Startup) && quoted_block.is_some() {
            eprintln!(
                "stock lane: first full quote done in {:?}",
                started.elapsed()
            );
        }
    }

    /// Rediscovers pools on schedule; otherwise refreshes token multipliers,
    /// which move with corporate actions.
    async fn refresh_universe(&mut self) {
        let due = self.discovered_at.is_none_or(|at| {
            at.elapsed() >= Duration::from_secs(self.config.rediscover_minutes * 60)
        });
        if !due {
            let Ok(assets) = fetch_assets(&self.http, &self.config.assets_url).await else {
                return;
            };
            for entry in &mut self.universe {
                // Only accept a refresh for the same contract we discovered pools for.
                entry.asset = assets
                    .get(&entry.asset.symbol)
                    .filter(|asset| asset.token == entry.asset.token)
                    .cloned()
                    .unwrap_or_else(|| entry.asset.clone());
            }
            return;
        }
        match discover(&self.config, &self.rpc, &self.http, self.usdg).await {
            Ok(found) => {
                let pools: usize = found.iter().map(|s| s.pools.len()).sum();
                self.radar.set_health(
                    "robinhood pools",
                    pools > 0,
                    format!("{pools} pools across {} symbols", found.len()),
                );
                self.universe = found;
                self.discovered_at = Some(Instant::now());
            }
            Err(error) => {
                self.radar.set_health(
                    "robinhood pools",
                    false,
                    format!("discovery failed: {error:#}"),
                );
                eprintln!("stock pool discovery failed: {error:#}");
            }
        }
    }

    /// Quotes `symbols` (all pools of each, pinned to one block) and their perp
    /// books. A `full` tick also refreshes funding listings and reference prices,
    /// which event-driven ticks reuse.
    async fn observe(
        &mut self,
        symbols: &[usize],
        full: bool,
        trigger: &'static str,
    ) -> Result<TickData> {
        let started = Instant::now();
        let observed_at = now_unix_ms();
        if full {
            let (hyperliquid, backpack, reference) = tokio::join!(
                fetch_hyperliquid_funding(&self.http, &self.config),
                fetch_backpack_funding(&self.http, &self.config),
                fetch_reference(&self.http, &self.config.prices_url),
            );
            self.hyperliquid_funding = hyperliquid;
            self.backpack_funding = backpack;
            self.reference = reference.unwrap_or_default();
        }
        let (quotes, hyperliquid, backpack) = tokio::join!(
            self.quote_pools(symbols),
            self.perp_books(true, symbols, full),
            self.perp_books(false, symbols, full),
        );
        let (block, quotes) = match quotes {
            Ok(result) => {
                self.radar.set_health(
                    "robinhood rpc",
                    true,
                    format!("quotes at block {} ({trigger})", result.0),
                );
                result
            }
            Err(error) => {
                self.radar
                    .set_health("robinhood rpc", false, format!("{error:#}"));
                return Err(error.context("Robinhood Chain quote multicall"));
            }
        };
        Ok(TickData {
            observed_at,
            block,
            quotes,
            hyperliquid,
            backpack,
            reference: self.reference.clone(),
            fetch_duration_ms: started.elapsed().as_millis() as u64,
            trigger,
        })
    }

    /// Every pool × size × side for this tick in one multicall (one block).
    async fn quote_pools(&self, symbols: &[usize]) -> Result<(u64, HashMap<QuoteKey, Decimal>)> {
        let pools_per_symbol: Vec<usize> = self.universe.iter().map(|e| e.pools.len()).collect();
        let keys: Vec<QuoteKey> = quote_keys(&pools_per_symbol, self.sizes.len())
            .into_iter()
            .filter(|key| symbols.contains(&key.0))
            .collect();
        let calls = keys
            .iter()
            .map(|&(symbol, size, pool, side)| {
                let entry = &self.universe[symbol];
                let amount = U256::from(token_raw(self.sizes[size])?);
                evm::quote_call(
                    &entry.pools[pool],
                    entry.asset.token,
                    self.usdg,
                    side,
                    amount,
                )
            })
            .collect::<Result<Vec<_>>>()?;
        let (block, results) = self.rpc.multicall(calls).await?;
        let quotes = keys
            .into_iter()
            .zip(results)
            .filter_map(|(key, result)| {
                let pool = &self.universe[key.0].pools[key.2];
                let amount = evm::decode_quote(pool, key.3, &result?).ok()?;
                Some((key, usdg_decimal(amount)?))
            })
            .collect();
        Ok((block, quotes))
    }

    async fn perp_books(
        &self,
        hyperliquid: bool,
        symbols: &[usize],
        report_health: bool,
    ) -> HashMap<String, PerpBook> {
        let (enabled, venue) = if hyperliquid {
            (!self.config.hyperliquid_dex.is_empty(), "hyperliquid")
        } else {
            (self.config.backpack_perps, "backpack perps")
        };
        if !enabled {
            return HashMap::new();
        }
        let entries: Vec<&SymbolPools> = symbols.iter().map(|&i| &self.universe[i]).collect();
        let books = if hyperliquid {
            fetch_hyperliquid(
                &self.http,
                &self.config,
                &entries,
                &self.hyperliquid_funding,
            )
            .await
        } else {
            fetch_backpack(&self.http, &self.config, &entries, &self.backpack_funding).await
        };
        if report_health {
            self.radar.set_health(
                venue,
                !books.is_empty(),
                format!("{}/{} books", books.len(), entries.len()),
            );
        }
        books
    }

    fn legs(&self, tick: &TickData, symbol_index: usize, size_index: usize) -> Vec<Leg> {
        let entry = &self.universe[symbol_index];
        let asset = &entry.asset;
        let mut legs: Vec<Leg> = entry
            .pools
            .iter()
            .enumerate()
            .map(|(pool_index, pool)| {
                let quote = |side| tick.quotes.get(&(symbol_index, size_index, pool_index, side)).copied();
                Leg {
                    venue: pool.label(),
                    is_perp: false,
                    buy_cost: quote(Side::Buy),
                    sell_proceeds: quote(Side::Sell),
                    taker_fee_bps: None,
                    detail: json!({"pool": pool.id(), "block": tick.block, "fees": "included in Uniswap quoter output"}),
                }
            })
            .collect();
        // Perp legs only when the token→share conversion is unambiguous.
        if !asset.active || asset.pending_multiplier {
            return legs;
        }
        let shares = self.sizes[size_index] * asset.multiplier;
        let perps = [
            (
                format!(
                    "hyperliquid:{}:{}",
                    self.config.hyperliquid_dex, asset.symbol
                ),
                tick.hyperliquid.get(&asset.symbol),
                self.hyperliquid_fee_bps,
            ),
            (
                format!("backpack:{}.US_USDC_PERP", asset.symbol),
                tick.backpack.get(&asset.symbol),
                self.backpack_fee_bps,
            ),
        ];
        legs.extend(perps.into_iter().filter_map(|(venue, book, fee)| {
            let book = book?;
            Some(Leg {
                venue,
                is_perp: true,
                buy_cost: book.walk(true, shares),
                sell_proceeds: book.walk(false, shares),
                taker_fee_bps: Some(fee),
                detail: json!({
                    "hedge_shares": shares.normalize().to_string(),
                    "funding_rate_hourly": book.funding_rate.map(|r| r.normalize().to_string()),
                }),
            })
        }));
        legs
    }

    fn publish_routes(&mut self, tick: &TickData, symbols: &[usize]) {
        let sizes = self.sizes.len();
        let pairs: Vec<(usize, usize)> = symbols
            .iter()
            .flat_map(|&symbol| (0..sizes).map(move |size| (symbol, size)))
            .collect();
        let edges: Vec<_> = pairs
            .into_iter()
            .flat_map(|(symbol, size)| {
                let legs = self.legs(tick, symbol, size);
                evaluate(&legs, self.gas_usd, self.min_gross_bps)
                    .into_iter()
                    .map(move |(edge, detail)| (symbol, size, edge, detail))
            })
            .collect();
        for (symbol, size, edge, detail) in edges {
            self.publish_edge(tick, symbol, size, edge, detail);
        }
    }

    fn publish_edge(
        &mut self,
        tick: &TickData,
        symbol_index: usize,
        size_index: usize,
        edge: RouteEdge,
        legs_detail: Value,
    ) {
        let health: Vec<(String, HealthReport)> = [edge.buy_venue.clone(), edge.sell_venue.clone()]
            .iter()
            .filter_map(|venue| self.leg_health(venue, tick.block))
            .collect();
        let pool_risks: Vec<String> = health
            .iter()
            .filter_map(|(venue, report)| pool_health::risk_line(venue, report))
            .collect();
        let pulled = health.iter().any(|(_, r)| r.level == HealthLevel::Pulled);
        let asset = &self.universe[symbol_index].asset;
        let size = self.sizes[size_index];
        let route_key = format!(
            "{}:{}:{}:{}",
            asset.symbol, edge.buy_venue, edge.sell_venue, size
        );
        let amounts = (edge.buy_cost, edge.sell_proceeds);
        if self.last_emitted.get(&route_key) == Some(&amounts) {
            return;
        }
        self.last_emitted.insert(route_key.clone(), amounts);
        let status = match (pulled, edge.settlement, edge.net) {
            (true, _, _) => "caution_pool_liquidity_withdrawn",
            (_, _, None) => "indicative_gross_edge_missing_fee_or_gas",
            (_, Settlement::Atomic, Some(_)) => "estimated_atomic_after_configured_gas",
            (_, _, Some(_)) => "estimated_basis_before_funding_and_holding_risk",
        };
        let pool_health_detail: serde_json::Map<String, Value> = health
            .into_iter()
            .map(|(venue, report)| (venue, json!(report)))
            .collect();
        if edge.settlement == Settlement::Atomic && !pulled {
            self.queue_dry_run(tick, symbol_index, size_index, &route_key, &edge);
        }
        let money = |value: Decimal| value.round_dp(6).normalize().to_string();
        self.radar.publish(Signal {
            observed_at_unix_ms: tick.observed_at,
            lane: LANE.to_owned(),
            market: asset.symbol.clone(),
            route_key,
            buy_venue: edge.buy_venue,
            sell_venue: edge.sell_venue,
            settlement: edge.settlement,
            base_size: size.normalize().to_string(),
            quote_symbol: "USD".to_owned(),
            buy_cost_quote: money(edge.buy_cost),
            sell_proceeds_quote: money(edge.sell_proceeds),
            gross_edge_quote: money(edge.gross),
            gross_edge_bps: edge.gross_bps.normalize().to_string(),
            net_edge_quote: edge.net.map(money),
            status: status.to_owned(),
            // Exchange book payloads have no source timestamp in this adapter;
            // fetch duration is recorded in detail, not presented as quote age.
            max_data_age_ms: None,
            agent_assessment: None,
            detail: json!({
                "token": asset.token.to_string(),
                "token_multiplier": asset.multiplier.normalize().to_string(),
                "rh_block": tick.block,
                "rh_trigger": tick.trigger,
                "quote_fetch_duration_ms": tick.fetch_duration_ms,
                "quote_source_age_ms": null,
                "quote_source_timestamps_available": false,
                "robinhood_reference_token_bid_ask": tick.reference.get(&asset.symbol),
                "assumption": "USDG, USDC and USD treated as 1:1",
                "economics": {
                    "gross_edge_scope": "quoted proceeds minus quoted buy cost; Uniswap swap fees are already included in quoter outputs",
                    "perp_taker_fees_usd": edge.modeled_perp_fees.map(money),
                    "perp_taker_fee_scope": "one-way entry fees only; future perp close fees and funding cashflows are excluded",
                    "robinhood_chain_gas_usd": edge.modeled_rh_gas.map(money),
                    "net_edge_scope": "gross edge less modeled perp taker fees and configured Robinhood Chain gas",
                },
                "legs": legs_detail,
                "pool_health": pool_health_detail,
                "risks": pool_risks,
            }),
        });
    }
}

impl StockLane {
    /// Hands an atomic route to the dry-run executor. A full queue drops the
    /// route: the next re-quote produces a fresher one.
    fn queue_dry_run(
        &self,
        tick: &TickData,
        symbol_index: usize,
        size_index: usize,
        route_key: &str,
        edge: &RouteEdge,
    ) {
        let Some(queue) = &self.exec else {
            return;
        };
        let entry = &self.universe[symbol_index];
        let pool = |venue: &str| {
            entry
                .pools
                .iter()
                .find(|pool| pool.label() == venue)
                .cloned()
        };
        let (Some(buy), Some(sell)) = (pool(&edge.buy_venue), pool(&edge.sell_venue)) else {
            return;
        };
        // v3↔v3 needs inventory; PoolArbExecutor only runs routes with a v4 leg.
        if !matches!(buy, PoolRef::V4 { .. }) && !matches!(sell, PoolRef::V4 { .. }) {
            return;
        }
        let scale = Decimal::from(10_u64.pow(u32::from(evm::USDG_DECIMALS)));
        let (Ok(token_amount), Some(quoted_gross)) = (
            token_raw(self.sizes[size_index]),
            (edge.gross * scale).to_u128(),
        ) else {
            return;
        };
        let _ = queue.try_send(RhExecCandidate {
            route_key: route_key.to_owned(),
            symbol: entry.asset.symbol.clone(),
            buy_venue: edge.buy_venue.clone(),
            sell_venue: edge.sell_venue.clone(),
            token: entry.asset.token,
            quote: self.usdg,
            token_amount: U256::from(token_amount),
            buy,
            sell,
            quoted_gross,
            block: tick.block,
        });
    }
}

async fn fetch_json(request: reqwest::RequestBuilder) -> Result<Value> {
    let response = request.send().await?;
    let status = response.status();
    ensure!(status.is_success(), "HTTP {status}");
    Ok(response.json().await?)
}

async fn fetch_assets(http: &reqwest::Client, url: &str) -> Result<HashMap<String, StockAsset>> {
    parse_assets(&fetch_json(http.get(url)).await?)
}

/// Robinhood's reference token bid/ask (already multiplier-adjusted). Reference only:
/// these are not executable quotes for a non-Authorised-Participant.
async fn fetch_reference(http: &reqwest::Client, url: &str) -> Result<HashMap<String, Value>> {
    let value = fetch_json(http.get(url)).await?;
    let mut out = HashMap::new();
    for quote in value
        .get("quotes")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if let Some(symbol) = quote.get("tokenSymbol").and_then(Value::as_str) {
            out.insert(
                symbol.to_owned(),
                json!({
                    "token_bid": quote.get("tokenBid"),
                    "token_ask": quote.get("tokenAsk"),
                    "halted": quote.get("isTradingHalt"),
                    "generated_at": quote.get("generatedAt"),
                }),
            );
        }
    }
    Ok(out)
}

/// Funding by coin for the configured HIP-3 dex; also the dex's coin listing.
async fn fetch_hyperliquid_funding(
    http: &reqwest::Client,
    config: &StocksConfig,
) -> HashMap<String, Decimal> {
    let mut funding = HashMap::new();
    if config.hyperliquid_dex.is_empty() {
        return funding;
    }
    if let Ok(value) = fetch_json(
        http.post(&config.hyperliquid_url)
            .json(&json!({"type": "metaAndAssetCtxs", "dex": config.hyperliquid_dex})),
    )
    .await
    {
        if let (Some(universe), Some(contexts)) = (
            value
                .get(0)
                .and_then(|meta| meta.get("universe"))
                .and_then(Value::as_array),
            value.get(1).and_then(Value::as_array),
        ) {
            funding.extend(universe.iter().zip(contexts).filter_map(|(meta, context)| {
                let name = meta.get("name").and_then(Value::as_str)?;
                let rate = context.get("funding").and_then(Value::as_str)?;
                Some((name.to_owned(), Decimal::from_str(rate).ok()?))
            }));
        }
    }
    funding
}

async fn fetch_hyperliquid(
    http: &reqwest::Client,
    config: &StocksConfig,
    entries: &[&SymbolPools],
    funding: &HashMap<String, Decimal>,
) -> HashMap<String, PerpBook> {
    let dex = &config.hyperliquid_dex;
    let requests = entries.iter().filter_map(|entry| {
        let coin = format!("{dex}:{}", entry.asset.symbol);
        // Only coins in the dex's own listing exist (xyz lists SP500, not SPY). If the
        // last listing request failed, skip Hyperliquid rather than probe blindly.
        if !funding.contains_key(&coin) {
            return None;
        }
        let request = http
            .post(&config.hyperliquid_url)
            .json(&json!({"type": "l2Book", "coin": coin}));
        Some(async move {
            let result = fetch_json(request)
                .await
                .and_then(|value| parse_hyperliquid_book(&value));
            (entry.asset.symbol.clone(), coin, result)
        })
    });
    let mut books = HashMap::new();
    for (symbol, coin, result) in futures_util::future::join_all(requests).await {
        match result {
            Ok(mut book) if !book.bids.is_empty() && !book.asks.is_empty() => {
                book.funding_rate = funding.get(&coin).copied();
                books.insert(symbol, book);
            }
            Ok(_) => {}
            Err(error) => eprintln!("Hyperliquid {coin} book unavailable: {error:#}"),
        }
    }
    books
}

async fn fetch_backpack_funding(
    http: &reqwest::Client,
    config: &StocksConfig,
) -> HashMap<String, Decimal> {
    let mut funding = HashMap::new();
    if !config.backpack_perps {
        return funding;
    }
    let base = config.backpack_rest_url.trim_end_matches('/');
    if let Ok(value) = fetch_json(http.get(format!("{base}/api/v1/markPrices"))).await {
        for mark in value.as_array().into_iter().flatten() {
            if let (Some(symbol), Some(rate)) = (
                mark.get("symbol").and_then(Value::as_str),
                mark.get("fundingRate")
                    .and_then(Value::as_str)
                    .and_then(|r| Decimal::from_str(r).ok()),
            ) {
                funding.insert(symbol.to_owned(), rate);
            }
        }
    }
    funding
}

async fn fetch_backpack(
    http: &reqwest::Client,
    config: &StocksConfig,
    entries: &[&SymbolPools],
    funding: &HashMap<String, Decimal>,
) -> HashMap<String, PerpBook> {
    let base = config.backpack_rest_url.trim_end_matches('/');
    let requests = entries.iter().map(|entry| {
        let market = format!("{}.US_USDC_PERP", entry.asset.symbol);
        let request = http
            .get(format!("{base}/api/v1/depth"))
            .query(&[("symbol", market.as_str()), ("limit", "100")]);
        async move {
            let result = fetch_json(request)
                .await
                .and_then(|value| parse_backpack_book(&value));
            (entry.asset.symbol.clone(), market, result)
        }
    });
    let mut books = HashMap::new();
    for (symbol, market, result) in futures_util::future::join_all(requests).await {
        // Not every Robinhood stock has a Backpack perp; errors stay quiet.
        if let Ok(mut book) = result {
            if !book.bids.is_empty() && !book.asks.is_empty() {
                book.funding_rate = funding.get(&market).copied();
                books.insert(symbol, book);
            }
        }
    }
    books
}

/// Resolves configured symbols through the official registry, then finds USDG pools
/// and keeps the deepest ones that are priced near Robinhood's reference.
async fn discover(
    config: &StocksConfig,
    rpc: &EvmRpc,
    http: &reqwest::Client,
    usdg: Address,
) -> Result<Vec<SymbolPools>> {
    let assets = fetch_assets(http, &config.assets_url)
        .await
        .context("official stock-token registry")?;
    let reference = fetch_reference(http, &config.prices_url)
        .await
        .unwrap_or_default();
    let mut out = Vec::new();
    for symbol in &config.symbols {
        let Some(asset) = assets.get(symbol) else {
            eprintln!("{symbol} is not in Robinhood's official stock-token registry; skipping");
            continue;
        };
        match discover_symbol(config, rpc, asset, usdg, reference.get(symbol)).await {
            Ok(pools) => {
                eprintln!(
                    "{symbol}: tracking {} USDG pool(s): {}",
                    pools.len(),
                    pools
                        .iter()
                        .map(PoolRef::label)
                        .collect::<Vec<_>>()
                        .join(", ")
                );
                out.push(SymbolPools {
                    asset: asset.clone(),
                    pools,
                });
            }
            // One symbol's RPC trouble must not blank the others.
            Err(error) => eprintln!("{symbol}: pool discovery failed, skipping: {error:#}"),
        }
    }
    ensure!(
        !out.is_empty(),
        "none of {:?} resolved to a tracked stock token",
        config.symbols
    );
    Ok(out)
}

async fn discover_symbol(
    config: &StocksConfig,
    rpc: &EvmRpc,
    asset: &StockAsset,
    usdg: Address,
    reference: Option<&Value>,
) -> Result<Vec<PoolRef>> {
    let band = Decimal::from_str(REFERENCE_BAND)?;
    {
        let mut candidates = rpc
            .discover_v4_pools(asset.token, usdg)
            .await
            .context("v4 pools")?;
        if config.include_v3 {
            candidates.extend(
                rpc.discover_v3_pools(asset.token, usdg)
                    .await
                    .context("v3 pools")?,
            );
        }
        if candidates.is_empty() {
            return Ok(Vec::new());
        }
        let liquidity = rpc.liquidity(&candidates).await?;
        // Probe each candidate with a 1-token quote each way to drop dead and dust pools.
        let one = U256::from(token_raw(Decimal::ONE)?);
        let mut probe_calls = Vec::new();
        for pool in &candidates {
            for side in [Side::Buy, Side::Sell] {
                probe_calls.push(evm::quote_call(pool, asset.token, usdg, side, one)?);
            }
        }
        let (_, probes) = rpc.multicall(probe_calls).await?;
        let reference_mid = reference.and_then(|quote| {
            let bid = Decimal::from_str(quote.get("token_bid")?.as_str()?).ok()?;
            let ask = Decimal::from_str(quote.get("token_ask")?.as_str()?).ok()?;
            Some((bid + ask) / Decimal::TWO)
        });
        let mut ranked: Vec<(u128, PoolRef)> = Vec::new();
        for (index, pool) in candidates.into_iter().enumerate() {
            let buy = probes[index * 2]
                .as_ref()
                .and_then(|d| evm::decode_quote(&pool, Side::Buy, d).ok())
                .and_then(usdg_decimal);
            let sell = probes[index * 2 + 1]
                .as_ref()
                .and_then(|d| evm::decode_quote(&pool, Side::Sell, d).ok())
                .and_then(usdg_decimal);
            let (Some(buy), Some(sell), Some(liquidity)) = (buy, sell, liquidity[index]) else {
                continue;
            };
            let mid = (buy + sell) / Decimal::TWO;
            if reference_mid.is_some_and(|reference| ((mid - reference) / reference).abs() > band) {
                continue;
            }
            ranked.push((liquidity, pool));
        }
        ranked.sort_by(|a, b| b.0.cmp(&a.0));
        Ok(ranked
            .into_iter()
            .take(config.max_pools_per_symbol)
            .map(|(_, pool)| pool)
            .collect())
    }
}

/// Stores `next` and reports true only when it differs from `current`.
fn replace_if_changed<T: PartialEq>(current: &mut T, next: T) -> bool {
    if *current == next {
        return false;
    }
    *current = next;
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(value: &str) -> Decimal {
        Decimal::from_str(value).unwrap()
    }

    fn leg(venue: &str, is_perp: bool, buy: &str, sell: &str, fee: Option<&str>) -> Leg {
        Leg {
            venue: venue.to_owned(),
            is_perp,
            buy_cost: Some(d(buy)),
            sell_proceeds: Some(d(sell)),
            taker_fee_bps: is_perp.then(|| fee.map(d)),
            detail: Value::Null,
        }
    }

    #[test]
    fn executor_minimum_profit_is_positive_usdg_and_never_assumed() {
        let mut config = StocksConfig::default();
        config.exec_dry_run.enabled = true;
        let error = config.validate().unwrap_err();
        assert!(
            format!("{error:#}").contains("zero minimum is refused"),
            "{error:#}"
        );

        config.costs.rh_gas_usd = Some("0.0201".to_owned());
        assert_eq!(
            config.exec_min_profit().unwrap(),
            20_100,
            "falls back to gas, in raw USDG"
        );
        config.exec_dry_run.min_profit_usdg = Some("0.0000001".to_owned());
        assert_eq!(
            config.exec_min_profit().unwrap(),
            1,
            "sub-unit minimums round up, not to zero"
        );
        config.exec_dry_run.min_profit_usdg = Some("0".to_owned());
        assert!(
            config.validate().is_err(),
            "an explicit zero is refused too"
        );
    }

    #[test]
    fn perp_book_walks_levels_and_refuses_thin_books() {
        let book = PerpBook {
            bids: vec![(d("100"), d("1")), (d("99"), d("2"))],
            asks: vec![(d("101"), d("1")), (d("102"), d("5"))],
            funding_rate: None,
        };
        assert_eq!(book.walk(false, d("2")), Some(d("199")), "1@100 + 1@99");
        assert_eq!(book.walk(true, d("1.5")), Some(d("152")), "1@101 + 0.5@102");
        assert_eq!(
            book.walk(false, d("4")),
            None,
            "only 3 shares of bids exist"
        );
    }

    #[test]
    fn classifies_pool_pairs_atomic_and_perp_pairs_basis() {
        let legs = vec![
            leg("rh:v4:a", false, "100", "99", None),
            leg("rh:v3:b", false, "102", "101", None),
            leg("hyperliquid:xyz:AAPL", true, "103", "102.5", Some("4.5")),
        ];
        let edges = evaluate(&legs, Some(d("0.02")), Decimal::ZERO);
        let find = |buy: &str, sell: &str| {
            edges
                .iter()
                .find(|(e, _)| e.buy_venue == buy && e.sell_venue == sell)
                .map(|(e, _)| e.clone())
        };

        let atomic = find("rh:v4:a", "rh:v3:b").expect("buy 100 on a, sell 101 on b");
        assert_eq!(atomic.settlement, Settlement::Atomic);
        assert_eq!(atomic.gross, d("1"));
        assert_eq!(atomic.net, Some(d("0.98")), "gross minus configured gas");

        let basis =
            find("rh:v4:a", "hyperliquid:xyz:AAPL").expect("buy token 100, sell perp 102.5");
        assert_eq!(basis.settlement, Settlement::BasisHedge);
        // 2.5 gross − 102.5 × 4.5 bps taker fee − 0.02 gas
        assert_eq!(
            basis.net,
            Some(d("2.5") - d("102.5") * d("4.5") / d("10000") - d("0.02"))
        );

        assert!(
            find("rh:v3:b", "rh:v4:a").is_none(),
            "negative edges are not signals"
        );
    }

    #[test]
    fn unknown_costs_leave_net_unknown() {
        let legs = vec![
            leg("rh:v4:a", false, "100", "99", None),
            leg("backpack:AAPL.US_USDC_PERP", true, "103", "102", None),
        ];
        let edges = evaluate(&legs, Some(d("0.02")), Decimal::ZERO);
        assert_eq!(edges.len(), 1);
        assert_eq!(
            edges[0].0.net, None,
            "perp taker fee unset → net unknown, not assumed zero"
        );
        let edges = evaluate(
            &legs[..1]
                .iter()
                .cloned()
                .chain([leg("rh:v3:b", false, "102", "101", None)])
                .collect::<Vec<_>>(),
            None,
            Decimal::ZERO,
        );
        assert_eq!(edges[0].0.net, None, "gas unset → atomic net unknown");
    }

    #[test]
    fn min_gross_threshold_filters_small_edges() {
        let legs = vec![
            leg("rh:v4:a", false, "100", "99", None),
            leg("rh:v3:b", false, "102", "100.05", None),
        ];
        assert_eq!(
            evaluate(&legs, None, d("0")).len(),
            1,
            "5 bps edge passes a 0 bps floor"
        );
        assert!(
            evaluate(&legs, None, d("10")).is_empty(),
            "5 bps edge fails a 10 bps floor"
        );
    }

    #[test]
    fn parses_official_assets_and_flags_pending_multipliers() {
        let value = json!({"assets": [
            {"tokenSymbol": "AAPL", "tokenDecimals": 18, "currentMultiplier": "1.0015", "pendingMultiplier": "",
             "status": "ASSET_STATUS_ACTIVE",
             "deployments": [{"chainId": 4663, "contractAddress": "0xaF3D76f1834A1d425780943C99Ea8A608f8a93f9"}]},
            {"tokenSymbol": "XYZ", "tokenDecimals": 18, "currentMultiplier": "1", "pendingMultiplier": "2",
             "status": "ASSET_STATUS_ACTIVE",
             "deployments": [{"chainId": 4663, "contractAddress": "0x0000000000000000000000000000000000000001"}]},
            {"tokenSymbol": "OTHERCHAIN", "tokenDecimals": 18, "currentMultiplier": "1",
             "deployments": [{"chainId": 1, "contractAddress": "0x0000000000000000000000000000000000000002"}]}
        ]});
        let assets = parse_assets(&value).unwrap();
        assert_eq!(assets["AAPL"].multiplier, d("1.0015"));
        assert!(!assets["AAPL"].pending_multiplier);
        assert!(assets["XYZ"].pending_multiplier);
        assert!(
            !assets.contains_key("OTHERCHAIN"),
            "only chain 4663 deployments count"
        );
    }

    #[test]
    fn duplicate_registry_symbols_fail_closed() {
        let entry = json!({"tokenSymbol": "AAPL", "tokenDecimals": 18, "currentMultiplier": "1",
            "deployments": [{"chainId": 4663, "contractAddress": "0xaF3D76f1834A1d425780943C99Ea8A608f8a93f9"}]});
        assert!(parse_assets(&json!({"assets": [entry.clone(), entry]})).is_err());
    }

    #[test]
    fn parses_both_perp_book_shapes_best_level_first() {
        let hl = parse_hyperliquid_book(&json!({"levels": [
            [{"px": "329.5", "sz": "2", "n": 1}, {"px": "329.61", "sz": "3", "n": 1}],
            [{"px": "329.7", "sz": "1", "n": 1}, {"px": "329.65", "sz": "4", "n": 2}]
        ]}))
        .unwrap();
        assert_eq!(hl.bids[0].0, d("329.61"));
        assert_eq!(hl.asks[0].0, d("329.65"));
        let bp = parse_backpack_book(&json!({
            "bids": [["329.72", "3.52"], ["329.76", "3.8"]],
            "asks": [["329.77", "15.16"], ["329.78", "5.87"]]
        }))
        .unwrap();
        assert_eq!(
            bp.bids[0],
            (d("329.76"), d("3.8")),
            "Backpack lists bids ascending"
        );
        assert_eq!(bp.asks[0].0, d("329.77"));
    }
}
