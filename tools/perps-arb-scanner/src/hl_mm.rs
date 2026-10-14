//! Hyperliquid paper market maker.
//!
//! Quotes a post-only bid/ask ladder around a fair value from the live book,
//! skewed against inventory, and simulates fills from the live public trade
//! stream. Nothing is signed or sent: this measures spread capture, fees and
//! adverse selection (fill markouts) before any live capital is involved.
//!
//! Ideas taken from MarkRBest/zo-market-maker-ts: post-only quotes aligned to the
//! venue's price grid and clamped not to cross the book, and only moving quotes
//! when fair value moved enough (its diff-based cancel/replace).
//!
//! Fill model (conservative): a resting bid fills only when a sell prints below
//! it, or at it while our bid was strictly the best bid (nobody queued ahead).
//! Asks mirror that. Queue position at shared levels is not modelled, so paper
//! results understate fills at crowded prices rather than overstate them.

use crate::radar::{now_unix_ms, Radar};
use anyhow::{bail, ensure, Context, Result};
use futures_util::{SinkExt, StreamExt};
use rust_decimal::{prelude::ToPrimitive, Decimal, RoundingStrategy};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{collections::HashMap, str::FromStr, sync::Arc, time::Duration};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct HlMmConfig {
    pub ws_url: String,
    pub info_url: String,
    pub coins: Vec<CoinConfig>,
    /// Stop quoting when the book is older than this.
    pub max_book_age_ms: u64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CoinConfig {
    /// Core perp (`BTC`) or HIP-3 perp (`xyz:AAPL`).
    pub coin: String,
    pub order_size_usd: String,
    #[serde(default = "default_levels")]
    pub levels: usize,
    /// Half-spread of the first level around fair value.
    pub half_spread_bps: String,
    #[serde(default = "default_level_step_bps")]
    pub level_step_bps: String,
    pub max_position_usd: String,
    /// Quote shift (against the position) when inventory is at `max_position_usd`.
    #[serde(default = "default_skew_bps")]
    pub skew_bps_at_max: String,
    /// Maker fee; defaults to Hyperliquid tier 0: 1.5 bps core, 3.0 bps HIP-3 (xyz is 2x).
    #[serde(default)]
    pub maker_fee_bps: Option<String>,
    #[serde(default = "default_requote_bps")]
    pub requote_threshold_bps: String,
    /// Stop quoting this coin after losing this much (mark-to-mid, after fees).
    pub max_drawdown_usd: String,
    #[serde(default)]
    pub fair_value: FairValue,
    /// Keep a resting order when its new target is within this many bps
    /// (preserves queue position and the venue's per-address action budget).
    #[serde(default = "default_hysteresis_bps")]
    pub hysteresis_bps: String,
    /// Toxicity gate: exponentially decayed signed taker flow (USD).
    #[serde(default = "default_flow_half_life_ms")]
    pub flow_half_life_ms: u64,
    /// Flow at which the gate is fully engaged.
    #[serde(default = "default_flow_threshold_usd")]
    pub flow_threshold_usd: String,
    /// Fair value leans with the flow by up to this many bps.
    #[serde(default = "default_flow_skew_bps")]
    pub flow_skew_bps: String,
    /// Both sides widen by up to this many bps under one-sided flow.
    #[serde(default = "default_flow_widen_bps")]
    pub flow_widen_bps: String,
}

fn default_hysteresis_bps() -> String {
    "0.5".to_owned()
}
fn default_flow_half_life_ms() -> u64 {
    10_000
}
fn default_flow_threshold_usd() -> String {
    "250000".to_owned()
}
fn default_flow_skew_bps() -> String {
    "2".to_owned()
}
fn default_flow_widen_bps() -> String {
    "3".to_owned()
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FairValue {
    #[default]
    Microprice,
    Mid,
}

fn default_levels() -> usize {
    2
}
fn default_level_step_bps() -> String {
    "3".to_owned()
}
fn default_skew_bps() -> String {
    "5".to_owned()
}
fn default_requote_bps() -> String {
    "1".to_owned()
}

impl Default for HlMmConfig {
    fn default() -> Self {
        let coin = |coin: &str, size: &str, spread: &str, max: &str| CoinConfig {
            coin: coin.to_owned(),
            order_size_usd: size.to_owned(),
            levels: default_levels(),
            half_spread_bps: spread.to_owned(),
            level_step_bps: default_level_step_bps(),
            max_position_usd: max.to_owned(),
            skew_bps_at_max: default_skew_bps(),
            maker_fee_bps: None,
            requote_threshold_bps: default_requote_bps(),
            max_drawdown_usd: "100".to_owned(),
            fair_value: FairValue::Microprice,
            hysteresis_bps: default_hysteresis_bps(),
            flow_half_life_ms: default_flow_half_life_ms(),
            flow_threshold_usd: default_flow_threshold_usd(),
            flow_skew_bps: default_flow_skew_bps(),
            flow_widen_bps: default_flow_widen_bps(),
        };
        Self {
            ws_url: "wss://api.hyperliquid.xyz/ws".to_owned(),
            info_url: "https://api.hyperliquid.xyz/info".to_owned(),
            coins: vec![
                coin("BTC", "200", "2", "1000"),
                coin("xyz:AAPL", "200", "5", "1000"),
            ],
            max_book_age_ms: 10_000,
        }
    }
}

/// Hyperliquid perp price rule: at most 5 significant figures and at most
/// `6 - sz_decimals` decimals; integers are always valid. `up` rounds towards +∞.
pub fn round_price(price: Decimal, sz_decimals: u32, up: bool) -> Option<Decimal> {
    if price <= Decimal::ZERO {
        return None;
    }
    let strategy = if up {
        RoundingStrategy::ToPositiveInfinity
    } else {
        RoundingStrategy::ToNegativeInfinity
    };
    let max_decimals = 6_u32.saturating_sub(sz_decimals);
    // Digits before the decimal point decide how many decimals 5 sig figs allow.
    let integer_digits = price.trunc().to_string().trim_start_matches('-').len() as u32;
    let sig_fig_decimals = if price >= Decimal::ONE {
        5_u32.saturating_sub(integer_digits)
    } else {
        // For prices below 1, leading zeros after the point don't count.
        let mut scaled = price;
        let mut leading_zeros = 0;
        while scaled < Decimal::new(1, 1) {
            scaled *= Decimal::TEN;
            leading_zeros += 1;
        }
        leading_zeros + 5
    };
    let rounded = price.round_dp_with_strategy(max_decimals.min(sig_fig_decimals), strategy);
    (rounded > Decimal::ZERO).then_some(rounded.normalize())
}

pub fn round_size(size: Decimal, sz_decimals: u32) -> Decimal {
    size.round_dp_with_strategy(sz_decimals, RoundingStrategy::ToZero)
        .normalize()
}

#[derive(Debug, Clone, Default)]
pub struct Top {
    pub bid: Decimal,
    pub bid_size: Decimal,
    pub ask: Decimal,
    pub ask_size: Decimal,
    pub time_ms: u64,
}

impl Top {
    pub fn fair(&self, model: FairValue) -> Option<Decimal> {
        if self.bid <= Decimal::ZERO || self.ask <= self.bid {
            return None;
        }
        let depth = self.bid_size + self.ask_size;
        Some(match model {
            FairValue::Mid => (self.bid + self.ask) / Decimal::TWO,
            // Size-weighted: heavier bids pull fair value towards the ask.
            FairValue::Microprice if depth > Decimal::ZERO => {
                (self.bid * self.ask_size + self.ask * self.bid_size) / depth
            }
            FairValue::Microprice => (self.bid + self.ask) / Decimal::TWO,
        })
    }

    pub fn mid(&self) -> Option<Decimal> {
        self.fair(FairValue::Mid)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Order {
    pub is_bid: bool,
    pub price: Decimal,
    pub size: Decimal,
}

/// Parameters for one coin in exact decimals.
#[derive(Debug, Clone)]
pub struct QuoteParams {
    pub order_size_usd: Decimal,
    pub levels: usize,
    pub half_spread_bps: Decimal,
    pub level_step_bps: Decimal,
    pub max_position_usd: Decimal,
    pub skew_bps_at_max: Decimal,
    pub sz_decimals: u32,
}

fn bps(value: Decimal) -> Decimal {
    value / Decimal::from(10_000)
}

/// Builds the ladder. Inventory skews both sides against the position; a side
/// that would grow the position past the limit is not quoted; post-only prices
/// never cross the current best bid/ask.
pub fn build_quotes(
    fair: Decimal,
    top: &Top,
    position: Decimal,
    params: &QuoteParams,
) -> Vec<Order> {
    let position_usd = position * fair;
    let utilisation = if params.max_position_usd > Decimal::ZERO {
        (position_usd / params.max_position_usd).clamp(-Decimal::ONE, Decimal::ONE)
    } else {
        Decimal::ZERO
    };
    // Long → shift quotes down (sell more eagerly, buy less); short → up.
    let skewed_fair = fair * (Decimal::ONE - bps(params.skew_bps_at_max) * utilisation);
    let size = round_size(params.order_size_usd / fair, params.sz_decimals);
    if size <= Decimal::ZERO {
        return Vec::new();
    }
    let mut orders = Vec::new();
    for level in 0..params.levels {
        let offset = bps(params.half_spread_bps + params.level_step_bps * Decimal::from(level));
        let can_buy = position_usd + params.order_size_usd * Decimal::from(level + 1)
            <= params.max_position_usd;
        let can_sell = -position_usd + params.order_size_usd * Decimal::from(level + 1)
            <= params.max_position_usd;
        if can_buy {
            let raw = (skewed_fair * (Decimal::ONE - offset)).min(top.ask - Decimal::new(1, 8));
            if let Some(price) =
                round_price(raw, params.sz_decimals, false).filter(|price| *price < top.ask)
            {
                orders.push(Order {
                    is_bid: true,
                    price,
                    size,
                });
            }
        }
        if can_sell {
            let raw = (skewed_fair * (Decimal::ONE + offset)).max(top.bid + Decimal::new(1, 8));
            if let Some(price) =
                round_price(raw, params.sz_decimals, true).filter(|price| *price > top.bid)
            {
                orders.push(Order {
                    is_bid: false,
                    price,
                    size,
                });
            }
        }
    }
    orders
}

#[derive(Debug, Clone, PartialEq)]
pub struct Fill {
    pub is_bid: bool,
    pub price: Decimal,
    pub size: Decimal,
    pub time_ms: u64,
    pub fair_at_fill: Decimal,
}

/// Matches one public trade against our resting orders. `aggressor_sold` is
/// Hyperliquid side "A" (the taker sold into bids).
pub fn match_trade(
    orders: &mut Vec<Order>,
    top_before: &Top,
    price: Decimal,
    mut size: Decimal,
    aggressor_sold: bool,
) -> Vec<(Order, Decimal)> {
    let mut fills = Vec::new();
    // Best-priced orders first on the side the aggressor hits.
    orders.sort_by(|a, b| {
        if aggressor_sold {
            b.price.cmp(&a.price)
        } else {
            a.price.cmp(&b.price)
        }
    });
    for order in orders.iter_mut() {
        if size <= Decimal::ZERO || order.is_bid != aggressor_sold || order.size <= Decimal::ZERO {
            continue;
        }
        let through = if order.is_bid {
            price < order.price
        } else {
            price > order.price
        };
        let alone_at_top = if order.is_bid {
            order.price > top_before.bid
        } else {
            order.price < top_before.ask
        };
        let at_price = price == order.price;
        if through || (at_price && alone_at_top) {
            let filled = size.min(order.size);
            order.size -= filled;
            size -= filled;
            fills.push((*order, filled));
        }
    }
    orders.retain(|order| order.size > Decimal::ZERO);
    fills
}

#[derive(Debug, Clone, Default)]
pub struct Book {
    /// Signed base position.
    pub position: Decimal,
    /// Quote cash (USD), after fees.
    pub cash: Decimal,
    pub fees_paid: Decimal,
    pub volume_usd: Decimal,
    pub fills: u64,
}

impl Book {
    pub fn apply(&mut self, is_bid: bool, price: Decimal, size: Decimal, maker_fee_bps: Decimal) {
        let notional = price * size;
        let fee = notional * bps(maker_fee_bps);
        if is_bid {
            self.position += size;
            self.cash -= notional;
        } else {
            self.position -= size;
            self.cash += notional;
        }
        self.cash -= fee;
        self.fees_paid += fee;
        self.volume_usd += notional;
        self.fills += 1;
    }

    /// Mark-to-mid P&L in USD.
    pub fn pnl(&self, mid: Decimal) -> Decimal {
        self.cash + self.position * mid
    }
}

/// Markout of a fill after a horizon, in bps of the fill price: positive means
/// the price moved in our favour (we bought below / sold above the later mid).
pub fn markout_bps(fill: &Fill, later_mid: Decimal) -> Decimal {
    let edge = if fill.is_bid {
        later_mid - fill.price
    } else {
        fill.price - later_mid
    };
    (edge / fill.price * Decimal::from(10_000)).round_dp(3)
}

const MARKOUT_HORIZONS_MS: [u64; 2] = [5_000, 30_000];

/// Exponentially decayed signed taker flow in USD (+ buys, − sells): the
/// "balance of signed imbalance" from markrbest.github.io 2021-05-21.
#[derive(Debug, Clone, Copy, Default)]
pub struct Flow {
    value: f64,
    updated_ms: u64,
}

impl Flow {
    pub fn at(&self, now_ms: u64, half_life_ms: u64) -> f64 {
        let elapsed = now_ms.saturating_sub(self.updated_ms) as f64;
        self.value * 0.5_f64.powf(elapsed / half_life_ms.max(1) as f64)
    }

    pub fn add(&mut self, signed_usd: f64, now_ms: u64, half_life_ms: u64) {
        self.value = self.at(now_ms, half_life_ms) + signed_usd;
        self.updated_ms = self.updated_ms.max(now_ms);
    }
}

/// Keeps each resting order whose replacement (same side and rank) is within
/// `tolerance` and has the same size; returns the merged ladder and the number of
/// cancel + place actions a live venue would need.
pub fn merge_with_hysteresis(
    old: &[Order],
    new: Vec<Order>,
    tolerance: Decimal,
) -> (Vec<Order>, u64) {
    let ranked = |orders: &[Order], is_bid: bool| {
        let mut side: Vec<Order> = orders
            .iter()
            .filter(|o| o.is_bid == is_bid)
            .copied()
            .collect();
        side.sort_by(|a, b| {
            if is_bid {
                b.price.cmp(&a.price)
            } else {
                a.price.cmp(&b.price)
            }
        });
        side
    };
    let mut merged = Vec::new();
    let mut actions = 0;
    for is_bid in [true, false] {
        let (before, after) = (ranked(old, is_bid), ranked(&new, is_bid));
        for (rank, target) in after.iter().enumerate() {
            match before.get(rank) {
                Some(resting)
                    if resting.size == target.size
                        && ((target.price - resting.price) / resting.price).abs() <= tolerance =>
                {
                    merged.push(*resting);
                }
                Some(_) => {
                    merged.push(*target);
                    actions += 2; // cancel + place (a modify on venues that support it)
                }
                None => {
                    merged.push(*target);
                    actions += 1;
                }
            }
        }
        actions += before.len().saturating_sub(after.len()) as u64;
    }
    (merged, actions)
}

struct CoinState {
    config: CoinConfig,
    params: QuoteParams,
    maker_fee_bps: Decimal,
    requote_threshold: Decimal,
    max_drawdown: Decimal,
    top: Top,
    orders: Vec<Order>,
    quoted_fair: Option<Decimal>,
    book: Book,
    pending_markouts: Vec<(Fill, usize)>,
    halted: Option<String>,
    /// Sum and count of resolved markouts at the longest horizon.
    markout_sum: Decimal,
    markout_count: u64,
    hysteresis: Decimal,
    flow: Flow,
    flow_threshold: f64,
    flow_skew_bps: Decimal,
    flow_widen_bps: Decimal,
    /// Flow intensity (−1..1) the resting quotes were built with.
    quoted_intensity: f64,
    /// Cancel + place actions a live venue would have needed.
    actions: u64,
}

fn decimal(value: &str, name: &str) -> Result<Decimal> {
    Decimal::from_str(value).with_context(|| format!("hl_mm.{name}: {value}"))
}

impl CoinState {
    fn new(config: CoinConfig, sz_decimals: u32) -> Result<Self> {
        let maker_fee_bps = match &config.maker_fee_bps {
            Some(fee) => decimal(fee, "maker_fee_bps")?,
            None if config.coin.contains(':') => Decimal::from(3),
            None => Decimal::new(15, 1),
        };
        let params = QuoteParams {
            order_size_usd: decimal(&config.order_size_usd, "order_size_usd")?,
            levels: config.levels.max(1),
            half_spread_bps: decimal(&config.half_spread_bps, "half_spread_bps")?,
            level_step_bps: decimal(&config.level_step_bps, "level_step_bps")?,
            max_position_usd: decimal(&config.max_position_usd, "max_position_usd")?,
            skew_bps_at_max: decimal(&config.skew_bps_at_max, "skew_bps_at_max")?,
            sz_decimals,
        };
        ensure!(
            params.order_size_usd > Decimal::ZERO,
            "{}: order_size_usd must be positive",
            config.coin
        );
        ensure!(
            params.half_spread_bps > maker_fee_bps,
            "{}: half spread {} bps must exceed the maker fee {} bps or every round trip loses",
            config.coin,
            params.half_spread_bps,
            maker_fee_bps
        );
        let hysteresis = decimal(&config.hysteresis_bps, "hysteresis_bps")?;
        let flow_threshold = config
            .flow_threshold_usd
            .parse::<f64>()
            .context("hl_mm.flow_threshold_usd")?
            .max(1.0);
        let flow_skew_bps = decimal(&config.flow_skew_bps, "flow_skew_bps")?;
        let flow_widen_bps = decimal(&config.flow_widen_bps, "flow_widen_bps")?;
        Ok(Self {
            requote_threshold: decimal(&config.requote_threshold_bps, "requote_threshold_bps")?,
            max_drawdown: decimal(&config.max_drawdown_usd, "max_drawdown_usd")?,
            maker_fee_bps,
            params,
            config,
            top: Top::default(),
            orders: Vec::new(),
            quoted_fair: None,
            book: Book::default(),
            pending_markouts: Vec::new(),
            halted: None,
            markout_sum: Decimal::ZERO,
            markout_count: 0,
            hysteresis,
            flow: Flow::default(),
            flow_threshold,
            flow_skew_bps,
            flow_widen_bps,
            quoted_intensity: 0.0,
            actions: 0,
        })
    }

    /// Replaces quotes when fair value moved past the requote threshold (or no
    /// quotes are resting); otherwise resting orders keep their queue position.
    fn requote(&mut self, max_book_age_ms: u64, now_ms: u64) {
        if self.halted.is_some() {
            self.orders.clear();
            return;
        }
        if now_ms.saturating_sub(self.top.time_ms) > max_book_age_ms {
            self.orders.clear();
            self.quoted_fair = None;
            return;
        }
        let Some(fair) = self.top.fair(self.config.fair_value) else {
            self.orders.clear();
            return;
        };
        let intensity = self.flow_intensity(now_ms);
        let moved = self
            .quoted_fair
            .is_none_or(|quoted| ((fair - quoted) / quoted).abs() > bps(self.requote_threshold));
        let flow_changed = (intensity - self.quoted_intensity).abs() > 0.25;
        if moved || flow_changed || self.orders.is_empty() {
            let (lean, widen) = self.flow_adjustment(intensity);
            let mut params = self.params.clone();
            params.half_spread_bps += widen;
            let target = build_quotes(
                fair * (Decimal::ONE + bps(lean)),
                &self.top,
                self.book.position,
                &params,
            );
            let (merged, actions) =
                merge_with_hysteresis(&self.orders, target, bps(self.hysteresis));
            self.orders = merged;
            self.actions += actions;
            self.quoted_fair = Some(fair);
            self.quoted_intensity = intensity;
        }
    }

    /// Signed flow over its threshold, clamped to −1..1 (+ = buyers lifting offers).
    fn flow_intensity(&self, now_ms: u64) -> f64 {
        (self.flow.at(now_ms, self.config.flow_half_life_ms) / self.flow_threshold).clamp(-1.0, 1.0)
    }

    /// (lean in bps with the flow, extra half-spread in bps) for an intensity.
    fn flow_adjustment(&self, intensity: f64) -> (Decimal, Decimal) {
        let strength = Decimal::try_from(intensity).unwrap_or_default();
        (
            self.flow_skew_bps * strength,
            self.flow_widen_bps * strength.abs(),
        )
    }

    fn on_trade(
        &mut self,
        price: Decimal,
        size: Decimal,
        aggressor_sold: bool,
        time_ms: u64,
    ) -> Vec<Fill> {
        let notional = f64_of(price * size);
        self.flow.add(
            if aggressor_sold { -notional } else { notional },
            time_ms,
            self.config.flow_half_life_ms,
        );
        let fair = self.top.mid().unwrap_or(price);
        let fills = match_trade(&mut self.orders, &self.top, price, size, aggressor_sold);
        let mut out = Vec::new();
        for (order, filled) in fills {
            self.book
                .apply(order.is_bid, order.price, filled, self.maker_fee_bps);
            let fill = Fill {
                is_bid: order.is_bid,
                price: order.price,
                size: filled,
                time_ms,
                fair_at_fill: fair,
            };
            self.pending_markouts.push((fill.clone(), 0));
            out.push(fill);
        }
        // A fill changes inventory, so the skew must move the ladder.
        if !out.is_empty() {
            self.quoted_fair = None;
        }
        out
    }

    fn check_drawdown(&mut self) {
        let Some(mid) = self.top.mid() else { return };
        let pnl = self.book.pnl(mid);
        if self.halted.is_none() && pnl < -self.max_drawdown {
            self.halted = Some(format!(
                "drawdown {pnl:.2} USD exceeded -{}",
                self.max_drawdown
            ));
            self.orders.clear();
        }
    }
}

async fn fetch_sz_decimals(
    http: &reqwest::Client,
    info_url: &str,
    coins: &[CoinConfig],
) -> Result<HashMap<String, u32>> {
    let mut dexes: Vec<String> = vec![String::new()];
    for coin in coins {
        if let Some((dex, _)) = coin.coin.split_once(':') {
            if !dexes.iter().any(|known| known == dex) {
                dexes.push(dex.to_owned());
            }
        }
    }
    let mut out = HashMap::new();
    for dex in dexes {
        let body = if dex.is_empty() {
            json!({"type": "meta"})
        } else {
            json!({"type": "meta", "dex": dex})
        };
        let meta: Value = http.post(info_url).json(&body).send().await?.json().await?;
        for asset in meta
            .get("universe")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if let (Some(name), Some(sz)) = (
                asset.get("name").and_then(Value::as_str),
                asset.get("szDecimals").and_then(Value::as_u64),
            ) {
                out.insert(name.to_owned(), sz as u32);
            }
        }
    }
    Ok(out)
}

fn parse_top(data: &Value) -> Option<Top> {
    let levels = data.get("levels")?.as_array()?;
    let level = |side: usize| -> Option<(Decimal, Decimal)> {
        let first = levels.get(side)?.as_array()?.first()?;
        Some((
            Decimal::from_str(first.get("px")?.as_str()?).ok()?,
            Decimal::from_str(first.get("sz")?.as_str()?).ok()?,
        ))
    };
    let (bid, bid_size) = level(0)?;
    let (ask, ask_size) = level(1)?;
    Some(Top {
        bid,
        bid_size,
        ask,
        ask_size,
        time_ms: data.get("time")?.as_u64()?,
    })
}

fn f64_of(value: Decimal) -> f64 {
    value.to_f64().unwrap_or(f64::NAN)
}

/// Runs the paper market maker until the process exits. `lines` (optional)
/// receives QuestDB ILP lines: `mm_fills`, `mm_markouts`, `mm_state`.
pub async fn run(
    config: HlMmConfig,
    radar: Arc<Radar>,
    lines: Option<mpsc::Sender<String>>,
) -> Result<()> {
    ensure!(!config.coins.is_empty(), "hl_mm.coins must not be empty");
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()?;
    let sz_decimals = fetch_sz_decimals(&http, &config.info_url, &config.coins).await?;
    let mut coins: HashMap<String, CoinState> = HashMap::new();
    for coin in &config.coins {
        let sz = *sz_decimals
            .get(&coin.coin)
            .with_context(|| format!("{} is not listed on Hyperliquid", coin.coin))?;
        coins.insert(coin.coin.clone(), CoinState::new(coin.clone(), sz)?);
    }
    eprintln!(
        "Hyperliquid paper market maker started for {:?} (no orders are sent)",
        coins.keys().collect::<Vec<_>>()
    );
    let mut reconnect_delay = Duration::from_secs(1);
    loop {
        match stream(&config, &mut coins, &radar, lines.as_ref()).await {
            Ok(()) => {}
            Err(error) => eprintln!("Hyperliquid stream ended: {error:#}"),
        }
        for state in coins.values_mut() {
            disconnect_coin(state, &radar, config.max_book_age_ms, now_unix_ms());
        }
        tokio::time::sleep(reconnect_delay).await;
        reconnect_delay = (reconnect_delay * 2).min(Duration::from_secs(30));
    }
}

fn disconnect_coin(state: &mut CoinState, radar: &Radar, max_book_age_ms: u64, now_ms: u64) {
    state.top = Top::default();
    report_coin(state, radar, None, now_ms, max_book_age_ms);
}

async fn stream(
    config: &HlMmConfig,
    coins: &mut HashMap<String, CoinState>,
    radar: &Radar,
    lines: Option<&mpsc::Sender<String>>,
) -> Result<()> {
    let (socket, _) = tokio_tungstenite::connect_async(config.ws_url.as_str())
        .await
        .context("connecting")?;
    let (mut writer, mut reader) = socket.split();
    for coin in coins.keys() {
        for kind in ["l2Book", "trades"] {
            let subscribe =
                json!({"method": "subscribe", "subscription": {"type": kind, "coin": coin}});
            writer.send(Message::Text(subscribe.to_string())).await?;
        }
    }
    let mut ping = tokio::time::interval(Duration::from_secs(30));
    let mut report = tokio::time::interval(Duration::from_secs(1));
    loop {
        tokio::select! {
            _ = ping.tick() => writer.send(Message::Text(json!({"method": "ping"}).to_string())).await?,
            _ = report.tick() => {
                let now = now_unix_ms();
                for state in coins.values_mut() {
                    state.requote(config.max_book_age_ms, now);
                    report_coin(state, radar, lines, now, config.max_book_age_ms);
                }
            }
            message = reader.next() => {
                let text = match message {
                    Some(Ok(Message::Text(text))) => text,
                    Some(Ok(Message::Close(frame))) => bail!("server closed: {frame:?}"),
                    Some(Ok(_)) => continue,
                    Some(Err(error)) => return Err(error.into()),
                    None => bail!("stream ended"),
                };
                handle_message(&text, coins, config.max_book_age_ms, lines);
            }
        }
    }
}

fn handle_message(
    text: &str,
    coins: &mut HashMap<String, CoinState>,
    max_book_age_ms: u64,
    lines: Option<&mpsc::Sender<String>>,
) {
    let Ok(value) = serde_json::from_str::<Value>(text) else {
        return;
    };
    match value.get("channel").and_then(Value::as_str) {
        Some("l2Book") => {
            let data = &value["data"];
            let Some(coin) = data.get("coin").and_then(Value::as_str) else {
                return;
            };
            let (Some(state), Some(top)) = (coins.get_mut(coin), parse_top(data)) else {
                return;
            };
            state.top = top;
            state.requote(max_book_age_ms, state.top.time_ms);
        }
        Some("trades") => {
            for trade in value["data"].as_array().into_iter().flatten() {
                on_trade(trade, coins, lines);
            }
        }
        _ => {}
    }
}

fn on_trade(
    trade: &Value,
    coins: &mut HashMap<String, CoinState>,
    lines: Option<&mpsc::Sender<String>>,
) {
    let field = |key: &str| trade.get(key).and_then(Value::as_str);
    let (Some(coin), Some(side), Some(px), Some(sz)) =
        (field("coin"), field("side"), field("px"), field("sz"))
    else {
        return;
    };
    let (Ok(price), Ok(size)) = (Decimal::from_str(px), Decimal::from_str(sz)) else {
        return;
    };
    let time_ms = trade
        .get("time")
        .and_then(Value::as_u64)
        .unwrap_or_else(now_unix_ms);
    let Some(state) = coins.get_mut(coin) else {
        return;
    };
    for fill in state.on_trade(price, size, side == "A", time_ms) {
        send(
            lines,
            crate::questdb::line(
                "mm_fills",
                &[
                    ("coin", coin),
                    ("side", if fill.is_bid { "buy" } else { "sell" }),
                ],
                &[
                    ("price", crate::questdb::Field::Float(f64_of(fill.price))),
                    ("size", crate::questdb::Field::Float(f64_of(fill.size))),
                    (
                        "fair_at_fill",
                        crate::questdb::Field::Float(f64_of(fill.fair_at_fill)),
                    ),
                    (
                        "position_after",
                        crate::questdb::Field::Float(f64_of(state.book.position)),
                    ),
                ],
                fill.time_ms.saturating_mul(1_000_000),
            ),
        );
    }
}

fn send(lines: Option<&mpsc::Sender<String>>, line: Option<String>) {
    if let (Some(lines), Some(line)) = (lines, line) {
        // Analytics is best-effort; a full queue drops the line.
        let _ = lines.try_send(line);
    }
}

fn report_coin(
    state: &mut CoinState,
    radar: &Radar,
    lines: Option<&mpsc::Sender<String>>,
    now_ms: u64,
    max_book_age_ms: u64,
) {
    let coin = state.config.coin.clone();
    let book_age_ms = now_ms.saturating_sub(state.top.time_ms);
    if state.top.mid().is_none() || book_age_ms > max_book_age_ms {
        state.orders.clear();
        state.quoted_fair = None;
        // Horizons crossed without current market data cannot be measured later
        // at the recovery price. Preserve only future horizons.
        state.pending_markouts.retain_mut(|(fill, next)| {
            while *next < MARKOUT_HORIZONS_MS.len()
                && now_ms >= fill.time_ms.saturating_add(MARKOUT_HORIZONS_MS[*next])
            {
                *next += 1;
            }
            *next < MARKOUT_HORIZONS_MS.len()
        });
        let status = if state.top.mid().is_none() {
            "no_book"
        } else {
            "stale_book"
        };
        radar.set_health(&format!("hl_mm {coin}"), false, status);
        radar.set_strategy(crate::strategy::StrategySnapshot {
            id: format!("hl_mm:{coin}"),
            name: format!("Hyperliquid market making {coin} (paper)"),
            kind: crate::strategy::StrategyKind::MarketMaking,
            apy_pct: None,
            edge_bps: None,
            capacity_usd: None,
            status: status.to_owned(),
            inputs: json!({
                "book_updated_at_unix_ms": state.top.time_ms,
                "book_age_ms": book_age_ms,
                "markouts_resolved": state.markout_count,
            }),
            risks: vec![
                "Market data is unavailable; elapsed markout horizons are omitted.".to_owned(),
            ],
            updated_at_unix_ms: now_ms,
        });
        return;
    }
    let Some(mid) = state.top.mid() else {
        radar.set_health(&format!("hl_mm {coin}"), false, "no book yet");
        return;
    };
    // Resolve markouts whose horizon has passed, using the current mid.
    let mut remaining = Vec::new();
    for (fill, next) in std::mem::take(&mut state.pending_markouts) {
        let mut next = next;
        while next < MARKOUT_HORIZONS_MS.len() && now_ms >= fill.time_ms + MARKOUT_HORIZONS_MS[next]
        {
            let horizon_at = fill.time_ms.saturating_add(MARKOUT_HORIZONS_MS[next]);
            if now_ms.saturating_sub(horizon_at) > max_book_age_ms {
                // No observation close enough to this horizon: a later recovery
                // price cannot stand in for the price we missed.
                next += 1;
                continue;
            }
            let markout = markout_bps(&fill, mid);
            if next + 1 == MARKOUT_HORIZONS_MS.len() {
                state.markout_sum += markout;
                state.markout_count += 1;
            }
            send(
                lines,
                crate::questdb::line(
                    "mm_markouts",
                    &[
                        ("coin", &coin),
                        ("side", if fill.is_bid { "buy" } else { "sell" }),
                    ],
                    &[
                        (
                            "horizon_s",
                            crate::questdb::Field::Int((MARKOUT_HORIZONS_MS[next] / 1_000) as i64),
                        ),
                        ("markout_bps", crate::questdb::Field::Float(f64_of(markout))),
                    ],
                    now_ms.saturating_mul(1_000_000),
                ),
            );
            next += 1;
        }
        if next < MARKOUT_HORIZONS_MS.len() {
            remaining.push((fill, next));
        }
    }
    state.pending_markouts = remaining;
    state.check_drawdown();
    let pnl = state.book.pnl(mid);
    let bids = state.orders.iter().filter(|order| order.is_bid).count();
    let asks = state.orders.len() - bids;
    radar.set_health(
        &format!("hl_mm {coin}"),
        state.halted.is_none(),
        match &state.halted {
            Some(reason) => format!("halted: {reason}"),
            None => format!(
                "paper pnl {:.2} USD, pos {} ({:.0} USD), {} fills, {}b/{}a quotes",
                f64_of(pnl),
                state.book.position.normalize(),
                f64_of(state.book.position * mid),
                state.book.fills,
                bids,
                asks
            ),
        },
    );
    let mean_markout = (state.markout_count > 0)
        .then(|| f64_of(state.markout_sum / Decimal::from(state.markout_count)));
    let mut risks = vec![
        "paper fills from a conservative model, not yet calibrated against live fills".to_owned(),
        "adverse selection: the edge shown is the mean 30 s markout per fill".to_owned(),
    ];
    if coin.contains(':') {
        risks.push("HIP-3 market: maker fee is 2x core perps".to_owned());
    }
    radar.set_strategy(crate::strategy::StrategySnapshot {
        id: format!("hl_mm:{coin}"),
        name: format!("Hyperliquid market making {coin} (paper)"),
        kind: crate::strategy::StrategyKind::MarketMaking,
        apy_pct: None,
        edge_bps: mean_markout,
        capacity_usd: Some(f64_of(
            state.params.order_size_usd * Decimal::from(state.params.levels),
        )),
        status: state.halted.clone().unwrap_or_else(|| "paper".to_owned()),
        inputs: json!({
            "book_updated_at_unix_ms": state.top.time_ms,
            "book_age_ms": book_age_ms,
            "pnl_usd": f64_of(pnl),
            "fills": state.book.fills,
            "volume_usd": f64_of(state.book.volume_usd),
            "fees_usd": f64_of(state.book.fees_paid),
            "position": state.book.position.normalize().to_string(),
            "markouts_resolved": state.markout_count,
            "maker_fee_bps": state.maker_fee_bps.normalize().to_string(),
            "flow_intensity": state.flow_intensity(now_ms),
            "venue_actions": state.actions,
        }),
        risks,
        updated_at_unix_ms: now_ms,
    });
    let best = |is_bid: bool| {
        state
            .orders
            .iter()
            .filter(|order| order.is_bid == is_bid)
            .map(|order| order.price)
            .reduce(|a, b| if is_bid { a.max(b) } else { a.min(b) })
            .map(f64_of)
            .unwrap_or(f64::NAN)
    };
    send(
        lines,
        crate::questdb::line(
            "mm_state",
            &[("coin", &coin)],
            &[
                ("mid", crate::questdb::Field::Float(f64_of(mid))),
                ("our_bid", crate::questdb::Field::Float(best(true))),
                ("our_ask", crate::questdb::Field::Float(best(false))),
                (
                    "position",
                    crate::questdb::Field::Float(f64_of(state.book.position)),
                ),
                ("pnl_usd", crate::questdb::Field::Float(f64_of(pnl))),
                (
                    "fees_usd",
                    crate::questdb::Field::Float(f64_of(state.book.fees_paid)),
                ),
                (
                    "volume_usd",
                    crate::questdb::Field::Float(f64_of(state.book.volume_usd)),
                ),
                ("fills", crate::questdb::Field::Int(state.book.fills as i64)),
            ],
            now_ms.saturating_mul(1_000_000),
        ),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(value: &str) -> Decimal {
        Decimal::from_str(value).unwrap()
    }

    #[test]
    fn prices_follow_hyperliquid_sig_fig_and_decimal_rules() {
        // BTC: szDecimals 5 → max 1 decimal, but 5 sig figs on 83,627 allows none.
        assert_eq!(round_price(d("83627.46"), 5, false), Some(d("83627")));
        assert_eq!(round_price(d("83627.46"), 5, true), Some(d("83628")));
        // AAPL ~329: 5 sig figs → 2 decimals; szDecimals 3 allows 3 → 2 wins.
        assert_eq!(round_price(d("329.8765"), 3, false), Some(d("329.87")));
        assert_eq!(round_price(d("329.8712"), 3, true), Some(d("329.88")));
        // Sub-1 price: leading zeros don't count as significant.
        assert_eq!(round_price(d("0.0123456"), 0, false), Some(d("0.012345")));
        // decimal cap (6 - szDecimals) binds before sig figs here.
        assert_eq!(round_price(d("1.23456"), 4, false), Some(d("1.23")));
    }

    fn params() -> QuoteParams {
        QuoteParams {
            order_size_usd: d("100"),
            levels: 2,
            half_spread_bps: d("5"),
            level_step_bps: d("5"),
            max_position_usd: d("250"),
            skew_bps_at_max: d("10"),
            sz_decimals: 3,
        }
    }

    fn top() -> Top {
        Top {
            bid: d("99.9"),
            bid_size: d("10"),
            ask: d("100.1"),
            ask_size: d("10"),
            time_ms: 0,
        }
    }

    #[test]
    fn flat_inventory_quotes_a_symmetric_ladder_inside_the_book_rules() {
        let orders = build_quotes(d("100"), &top(), Decimal::ZERO, &params());
        let bids: Vec<_> = orders
            .iter()
            .filter(|o| o.is_bid)
            .map(|o| o.price)
            .collect();
        let asks: Vec<_> = orders
            .iter()
            .filter(|o| !o.is_bid)
            .map(|o| o.price)
            .collect();
        assert_eq!(
            bids,
            [d("99.95"), d("99.9")],
            "5 bps then 10 bps below fair"
        );
        assert_eq!(asks, [d("100.05"), d("100.1")]);
        assert!(
            orders.iter().all(|o| o.size == d("1")),
            "100 USD at 100 = 1 unit"
        );
    }

    #[test]
    fn long_inventory_skews_down_and_stops_buying_at_the_limit() {
        // +2 units = 200 USD of 250 max → utilisation 0.8 → fair shifted down 8 bps.
        let orders = build_quotes(d("100"), &top(), d("2"), &params());
        let best_ask = orders
            .iter()
            .filter(|o| !o.is_bid)
            .map(|o| o.price)
            .min()
            .unwrap();
        assert!(
            best_ask < d("100.05"),
            "long → sell more eagerly, got {best_ask}"
        );
        assert!(
            orders.iter().filter(|o| o.is_bid).count() == 0,
            "another 100 USD buy would breach 250"
        );
    }

    #[test]
    fn post_only_quotes_never_cross_a_tight_book() {
        let tight = Top {
            bid: d("99.99"),
            bid_size: d("1"),
            ask: d("100.00"),
            ask_size: d("1"),
            time_ms: 0,
        };
        // Fair far above the book would put our bid through the ask; it must clamp.
        let orders = build_quotes(d("101"), &tight, Decimal::ZERO, &params());
        assert!(orders
            .iter()
            .filter(|o| o.is_bid)
            .all(|o| o.price < tight.ask));
        assert!(orders
            .iter()
            .filter(|o| !o.is_bid)
            .all(|o| o.price > tight.bid));
    }

    #[test]
    fn fills_need_a_trade_through_our_price_or_at_it_when_alone_on_top() {
        let book_top = top();
        let mut orders = vec![
            Order {
                is_bid: true,
                price: d("99.95"),
                size: d("1"),
            }, // improves the 99.9 best bid
            Order {
                is_bid: true,
                price: d("99.9"),
                size: d("1"),
            }, // joins the queue at best bid
        ];
        // A sell at 99.9: fills our improving bid (99.95 > 99.9 is "through"), not the queued one.
        let fills = match_trade(&mut orders, &book_top, d("99.9"), d("5"), true);
        assert_eq!(fills.len(), 1);
        assert_eq!(fills[0].0.price, d("99.95"));
        assert_eq!(orders.len(), 1, "the queued bid at 99.9 stays");
        // A buy trade never touches bids.
        assert!(match_trade(&mut orders, &book_top, d("99.8"), d("5"), false).is_empty());
        // A sell through 99.9 fills it, partially limited by trade size.
        let fills = match_trade(&mut orders, &book_top, d("99.85"), d("0.4"), true);
        assert_eq!(fills[0].1, d("0.4"));
        assert_eq!(orders[0].size, d("0.6"));
    }

    #[test]
    fn round_trip_accounting_charges_maker_fees_on_both_legs() {
        let mut book = Book::default();
        book.apply(true, d("100"), d("1"), d("1.5"));
        book.apply(false, d("100.1"), d("1"), d("1.5"));
        // +0.10 spread − fees (0.015 + 0.015015)
        assert_eq!(book.position, Decimal::ZERO);
        assert_eq!(book.pnl(d("100")), d("0.1") - d("0.015") - d("0.015015"));
    }

    #[test]
    fn markouts_are_positive_when_price_moves_our_way() {
        let bought = Fill {
            is_bid: true,
            price: d("100"),
            size: d("1"),
            time_ms: 0,
            fair_at_fill: d("100"),
        };
        assert_eq!(markout_bps(&bought, d("100.1")), d("10"));
        assert_eq!(
            markout_bps(&bought, d("99.9")),
            d("-10"),
            "adverse selection shows as negative"
        );
    }

    #[test]
    fn flow_decays_by_half_life() {
        let mut flow = Flow::default();
        flow.add(1_000.0, 0, 10_000);
        assert!((flow.at(10_000, 10_000) - 500.0).abs() < 1e-9);
        flow.add(-500.0, 10_000, 10_000);
        assert!(
            flow.at(10_000, 10_000).abs() < 1e-9,
            "opposite flow cancels"
        );
    }

    #[test]
    fn one_sided_buying_leans_quotes_up_and_widens_them() {
        let mut state = CoinState::new(HlMmConfig::default().coins[0].clone(), 5).unwrap();
        let now = now_unix_ms();
        state.top = Top {
            bid: d("100000"),
            bid_size: d("1"),
            ask: d("100010"),
            ask_size: d("1"),
            time_ms: now,
        };
        state.requote(10_000, now);
        let calm_ask = state
            .orders
            .iter()
            .filter(|o| !o.is_bid)
            .map(|o| o.price)
            .min()
            .unwrap();
        let calm_bid = state
            .orders
            .iter()
            .filter(|o| o.is_bid)
            .map(|o| o.price)
            .max()
            .unwrap();
        // Heavy buying through the offer (no fills: prices far away).
        state.on_trade(d("100500"), d("5"), false, now);
        state.requote(10_000, now);
        let hot_ask = state
            .orders
            .iter()
            .filter(|o| !o.is_bid)
            .map(|o| o.price)
            .min()
            .unwrap();
        let hot_bid = state
            .orders
            .iter()
            .filter(|o| o.is_bid)
            .map(|o| o.price)
            .max()
            .unwrap();
        assert!(
            hot_ask > calm_ask,
            "ask leans up and widens under buy flow: {calm_ask} -> {hot_ask}"
        );
        assert!(hot_ask - hot_bid > calm_ask - calm_bid, "spread widens");
    }

    #[test]
    fn hysteresis_keeps_close_orders_and_counts_actions() {
        let order = |is_bid, price: &str| Order {
            is_bid,
            price: d(price),
            size: d("1"),
        };
        let old = vec![order(true, "99.95"), order(false, "100.05")];
        let (merged, actions) = merge_with_hysteresis(
            &old,
            vec![order(true, "99.951"), order(false, "100.2")],
            bps(d("0.5")),
        );
        assert!(
            merged.contains(&order(true, "99.95")),
            "1 bp-fraction move keeps the resting bid"
        );
        assert!(
            merged.contains(&order(false, "100.2")),
            "15 bp move replaces the ask"
        );
        assert_eq!(actions, 2, "one cancel + one place");
        let (_, removed) = merge_with_hysteresis(&old, vec![order(true, "99.95")], bps(d("0.5")));
        assert_eq!(removed, 1, "a dropped level costs a cancel");
    }

    #[test]
    fn a_spread_inside_the_maker_fee_is_rejected() {
        let mut config = HlMmConfig::default().coins[0].clone();
        config.half_spread_bps = "1".to_owned();
        assert!(
            CoinState::new(config, 5).is_err(),
            "1 bps half spread < 1.5 bps maker fee"
        );
    }

    #[test]
    fn drawdown_halts_quoting() {
        let mut state = CoinState::new(HlMmConfig::default().coins[0].clone(), 5).unwrap();
        state.top = Top {
            bid: d("99"),
            bid_size: d("1"),
            ask: d("101"),
            ask_size: d("1"),
            time_ms: now_unix_ms(),
        };
        state.book.apply(true, d("250"), d("1"), Decimal::ZERO); // -150 USD at mid 100, past the 100 limit
        state.check_drawdown();
        assert!(state.halted.is_some());
        state.requote(10_000, now_unix_ms());
        assert!(state.orders.is_empty(), "a halted coin quotes nothing");
    }
    #[test]
    fn stalled_book_is_unavailable_and_does_not_resolve_markouts() {
        let radar = Radar::new(10, None, false);
        let mut state = CoinState::new(HlMmConfig::default().coins[0].clone(), 5).unwrap();
        state.top = Top {
            bid: d("99"),
            bid_size: d("1"),
            ask: d("101"),
            ask_size: d("1"),
            time_ms: 1_000,
        };
        state.orders = vec![Order {
            is_bid: true,
            price: d("100"),
            size: d("1"),
        }];
        assert_eq!(state.on_trade(d("99"), d("1"), true, 1_000).len(), 1);
        state.requote(1_000, 32_000);
        report_coin(&mut state, &radar, None, 32_000, 1_000);
        let snapshot = radar.strategies().into_iter().next().unwrap();
        assert_eq!(
            snapshot.status, "stale_book",
            "stalled market data must be explicit"
        );
        assert!(!radar.health()[0].ok);
        assert_eq!(snapshot.edge_bps, None);
        assert_eq!(snapshot.capacity_usd, None);
        assert_eq!(
            snapshot.inputs["markouts_resolved"], 0,
            "an old mid cannot measure a later horizon"
        );
        state.top.time_ms = 32_000;
        state.requote(1_000, 32_000);
        report_coin(&mut state, &radar, None, 32_000, 1_000);
        let recovered = radar.strategies().into_iter().next().unwrap();
        assert_eq!(recovered.status, "paper");
        assert!(radar.health()[0].ok);
        assert!(recovered.capacity_usd.is_some());
        assert_eq!(
            recovered.inputs["markouts_resolved"], 0,
            "recovery cannot invent an outage markout"
        );
        state.orders = vec![Order {
            is_bid: true,
            price: d("100"),
            size: d("1"),
        }];
        state.on_trade(d("99"), d("1"), true, 32_000);
        state.top.time_ms = 62_000;
        report_coin(&mut state, &radar, None, 62_000, 1_000);
        assert_eq!(
            radar.strategies()[0].inputs["markouts_resolved"],
            1,
            "fresh post-recovery fills still produce markouts"
        );
    }
    #[test]
    fn recovery_price_cannot_measure_a_missed_markout_horizon() {
        let radar = Radar::new(10, None, false);
        let mut state = CoinState::new(HlMmConfig::default().coins[0].clone(), 5).unwrap();
        state.top = Top {
            bid: d("99"),
            bid_size: d("1"),
            ask: d("101"),
            ask_size: d("1"),
            time_ms: 1_000,
        };
        state.orders = vec![Order {
            is_bid: true,
            price: d("100"),
            size: d("1"),
        }];
        state.on_trade(d("99"), d("1"), true, 1_000);
        state.top.time_ms = 45_000;
        report_coin(&mut state, &radar, None, 45_000, 1_000);
        assert_eq!(
            radar.strategies()[0].inputs["markouts_resolved"],
            0,
            "a fresh recovery book cannot measure an overdue 30s horizon"
        );
    }

    #[test]
    fn disconnected_stream_invalidates_the_strategy_snapshot() {
        let radar = Radar::new(10, None, false);
        let mut state = CoinState::new(HlMmConfig::default().coins[0].clone(), 5).unwrap();
        state.top = Top {
            bid: d("99"),
            bid_size: d("1"),
            ask: d("101"),
            ask_size: d("1"),
            time_ms: 1_000,
        };
        report_coin(&mut state, &radar, None, 1_000, 1_000);
        disconnect_coin(&mut state, &radar, 1_000, 1_500);
        let snapshot = &radar.strategies()[0];
        assert_eq!(
            snapshot.status, "no_book",
            "disconnect must invalidate previously active strategy"
        );
        assert_eq!(snapshot.capacity_usd, None);
        assert!(!radar.health()[0].ok);
    }
}
