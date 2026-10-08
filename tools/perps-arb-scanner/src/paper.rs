//! Event-backed paper position ledger for two-leg route observations.
//!
//! Scanner signals seed candidate records, never fills. A paper simulator may
//! report each leg's fills independently, including partial fills, and report
//! signed funding cashflows for perpetual legs. The ledger never submits orders.

use crate::radar::{now_unix_ms, Settlement, Signal};
use anyhow::{ensure, Context, Result};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::HashMap,
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    str::FromStr,
    sync::Mutex,
};

const MAX_TRADES: usize = 1_000;
const MAX_EVENTS_PER_TRADE: usize = 2_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstrumentKind {
    Spot,
    Perpetual,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LegId {
    Buy,
    Sell,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PaperFill {
    #[serde(default)]
    pub event_id: String,
    pub quantity_base: String,
    pub price_quote: String,
    /// Unknown stays `None`; it is never silently treated as zero.
    pub fee_quote: Option<String>,
    pub reported_at_unix_ms: u64,
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PaperLeg {
    pub id: LegId,
    pub venue: String,
    pub side: LegId,
    pub instrument: InstrumentKind,
    /// Number of route-market base units represented by one unit on this venue.
    /// For a token/perp hedge this converts perp shares back through the token multiplier.
    pub market_base_per_leg_unit: String,
    pub target_base: String,
    pub observed_quote_amount: String,
    pub filled_base: String,
    pub average_fill_price_quote: Option<String>,
    pub fees_quote: Option<String>,
    pub fill_status: String,
    /// Venue-reported hourly rate from the signal, when available.
    pub funding_rate_hourly: Option<String>,
    /// Projected current carry on this leg, not accrued funding.
    pub projected_funding_per_hour_quote: Option<String>,
    pub fills: Vec<PaperFill>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PaperFundingEvent {
    #[serde(default)]
    pub event_id: String,
    pub leg_id: LegId,
    /// Signed cashflow in quote currency: positive received, negative paid.
    pub cashflow_quote: String,
    pub funding_rate: Option<String>,
    pub reported_at_unix_ms: u64,
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PaperTrade {
    pub id: String,
    pub signal_route_key: String,
    pub lane: String,
    pub market: String,
    pub settlement: Settlement,
    pub observed_at_unix_ms: u64,
    pub updated_at_unix_ms: u64,
    pub quote_symbol: String,
    pub target_base: String,
    pub quoted_gross_edge_quote: String,
    /// `None` means at least one fee input is unknown.
    pub quoted_net_edge_quote: Option<String>,
    pub buy_leg: PaperLeg,
    pub sell_leg: PaperLeg,
    /// Signed buy fills minus sell fills; nonzero means unmatched venue exposure.
    pub unmatched_base: String,
    pub fill_status: String,
    /// `not_applicable` for spot/spot, `awaiting_events` for a perpetual leg,
    /// and `reported` once at least one funding cashflow has been recorded.
    pub funding_status: String,
    pub funding_cashflow_quote: Option<String>,
    /// Current-rate estimate from reported hourly rates and filled notionals.
    pub projected_funding_per_hour_quote: Option<String>,
    pub funding_events: Vec<PaperFundingEvent>,
    /// Entry cashflow is not realized P&L; positions still require closing marks.
    pub entry_cashflow_quote: Option<String>,
    pub mark_to_market_pnl_quote: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PaperFillRequest {
    pub event_id: String,
    pub trade_id: String,
    pub leg_id: LegId,
    pub quantity_base: String,
    pub price_quote: String,
    #[serde(default)]
    pub fee_quote: Option<String>,
    #[serde(default)]
    pub reported_at_unix_ms: Option<u64>,
    #[serde(default)]
    pub source: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PaperFundingRequest {
    pub event_id: String,
    pub trade_id: String,
    pub leg_id: LegId,
    /// Signed cashflow in quote currency. Positive means received.
    pub cashflow_quote: String,
    #[serde(default)]
    pub funding_rate: Option<String>,
    #[serde(default)]
    pub reported_at_unix_ms: Option<u64>,
    #[serde(default)]
    pub source: Option<String>,
}

pub struct PaperLedger {
    trades: Mutex<HashMap<String, PaperTrade>>,
    record_path: Option<PathBuf>,
    recovery_error: Option<String>,
}

impl PaperLedger {
    pub fn new(record_dir: Option<&Path>) -> Self {
        let record_path = record_dir.map(|dir| dir.join("paper-trades.jsonl"));
        let loaded = record_path
            .as_deref()
            .map(load_trades)
            .unwrap_or_else(|| Ok(HashMap::new()));
        let (trades, recovery_error) = match loaded {
            Ok(trades) => (trades, None),
            Err(error) => (
                HashMap::new(),
                Some(format!("paper recovery failed: {error:#}")),
            ),
        };
        Self {
            trades: Mutex::new(trades),
            record_path,
            recovery_error,
        }
    }

    /// Opens an observed candidate. Its quoted size and edge are not fills.
    pub fn observe(&self, signal: &Signal) -> Result<()> {
        self.ensure_recovered()?;
        if signal.settlement == Settlement::Atomic {
            return Ok(());
        }
        let trade = PaperTrade::from_signal(signal)?;
        let mut trades = self.lock();
        if trades.contains_key(&trade.id) {
            return Ok(());
        }
        self.persist(&trade)?;
        trades.insert(trade.id.clone(), trade);
        trim(&mut trades);
        Ok(())
    }

    pub fn record_fill(&self, request: PaperFillRequest) -> Result<PaperTrade> {
        self.ensure_recovered()?;
        let mut trades = self.lock();
        let previous = trades
            .get(&request.trade_id)
            .cloned()
            .with_context(|| format!("paper trade {} not found", request.trade_id))?;
        ensure!(
            !request.event_id.trim().is_empty() && request.event_id.len() <= 256,
            "event_id must contain 1..256 bytes"
        );
        if let Some(event) = previous
            .leg(request.leg_id)
            .fills
            .iter()
            .find(|event| event.event_id == request.event_id)
        {
            ensure!(
                decimal(&event.quantity_base, "quantity_base")?
                    == decimal(&request.quantity_base, "quantity_base")?
                    && decimal(&event.price_quote, "price_quote")?
                        == decimal(&request.price_quote, "price_quote")?
                    && optional_decimal(event.fee_quote.as_deref(), "fee_quote")?
                        == optional_decimal(request.fee_quote.as_deref(), "fee_quote")?
                    && request
                        .reported_at_unix_ms
                        .is_none_or(|time| time == event.reported_at_unix_ms)
                    && request
                        .source
                        .as_deref()
                        .filter(|source| !source.trim().is_empty())
                        .unwrap_or("paper_simulator")
                        == event.source,
                "event_id already exists with different fill data"
            );
            return Ok(previous);
        }
        let mut updated = previous.clone();
        let quantity = positive_decimal(&request.quantity_base, "quantity_base")?;
        let price = positive_decimal(&request.price_quote, "price_quote")?;
        if let Some(fee) = &request.fee_quote {
            nonnegative_decimal(fee, "fee_quote")?;
        }
        let leg = updated.leg_mut(request.leg_id);
        ensure!(
            leg.fills.len() < MAX_EVENTS_PER_TRADE,
            "paper leg reached its fill-event limit"
        );
        let filled = decimal(&leg.filled_base, "stored filled_base")?;
        let target = decimal(&leg.target_base, "stored target_base")?;
        let next_filled = filled
            .checked_add(quantity)
            .context("paper fill size overflow")?;
        ensure!(
            next_filled <= target,
            "paper fill exceeds remaining target on {:?} leg ({} remaining)",
            request.leg_id,
            target
                .checked_sub(filled)
                .context("paper remaining size underflow")?
                .normalize()
        );
        leg.fills.push(PaperFill {
            event_id: request.event_id,
            quantity_base: quantity.normalize().to_string(),
            price_quote: price.normalize().to_string(),
            fee_quote: request
                .fee_quote
                .as_deref()
                .map(|fee| decimal(fee, "fee_quote").map(|value| value.normalize().to_string()))
                .transpose()?,
            reported_at_unix_ms: request.reported_at_unix_ms.unwrap_or_else(now_unix_ms),
            source: request
                .source
                .filter(|source| !source.trim().is_empty())
                .unwrap_or_else(|| "paper_simulator".to_owned()),
        });
        update_derived(&mut updated)?;
        updated.updated_at_unix_ms = now_unix_ms();
        self.persist(&updated)?;
        trades.insert(updated.id.clone(), updated.clone());
        Ok(updated)
    }

    pub fn record_funding(&self, request: PaperFundingRequest) -> Result<PaperTrade> {
        self.ensure_recovered()?;
        let mut trades = self.lock();
        let previous = trades
            .get(&request.trade_id)
            .cloned()
            .with_context(|| format!("paper trade {} not found", request.trade_id))?;
        ensure!(
            !request.event_id.trim().is_empty() && request.event_id.len() <= 256,
            "event_id must contain 1..256 bytes"
        );
        if let Some(event) = previous
            .funding_events
            .iter()
            .find(|event| event.event_id == request.event_id)
        {
            ensure!(
                event.leg_id == request.leg_id
                    && decimal(&event.cashflow_quote, "cashflow_quote")?
                        == decimal(&request.cashflow_quote, "cashflow_quote")?
                    && optional_decimal(event.funding_rate.as_deref(), "funding_rate")?
                        == optional_decimal(request.funding_rate.as_deref(), "funding_rate")?
                    && request
                        .reported_at_unix_ms
                        .is_none_or(|time| time == event.reported_at_unix_ms)
                    && request
                        .source
                        .as_deref()
                        .filter(|source| !source.trim().is_empty())
                        .unwrap_or("paper_simulator")
                        == event.source,
                "event_id already exists with different funding data"
            );
            return Ok(previous);
        }
        let mut updated = previous.clone();
        let leg = updated.leg(request.leg_id);
        ensure!(
            leg.instrument == InstrumentKind::Perpetual,
            "funding is only accepted for a leg identified as perpetual"
        );
        ensure!(
            decimal(&leg.filled_base, "leg.filled_base")? > Decimal::ZERO,
            "funding requires a reported paper fill on that perpetual leg"
        );
        ensure!(
            updated.funding_events.len() < MAX_EVENTS_PER_TRADE,
            "paper trade reached its funding-event limit"
        );
        let cashflow = decimal(&request.cashflow_quote, "cashflow_quote")?;
        if let Some(rate) = &request.funding_rate {
            decimal(rate, "funding_rate")?;
        }
        updated.funding_events.push(PaperFundingEvent {
            event_id: request.event_id,
            leg_id: request.leg_id,
            cashflow_quote: cashflow.normalize().to_string(),
            funding_rate: request
                .funding_rate
                .as_deref()
                .map(|rate| {
                    decimal(rate, "funding_rate").map(|value| value.normalize().to_string())
                })
                .transpose()?,
            reported_at_unix_ms: request.reported_at_unix_ms.unwrap_or_else(now_unix_ms),
            source: request
                .source
                .filter(|source| !source.trim().is_empty())
                .unwrap_or_else(|| "paper_simulator".to_owned()),
        });
        update_derived(&mut updated)?;
        updated.updated_at_unix_ms = now_unix_ms();
        self.persist(&updated)?;
        trades.insert(updated.id.clone(), updated.clone());
        Ok(updated)
    }

    pub fn trades(&self, limit: usize) -> Vec<PaperTrade> {
        let mut rows: Vec<_> = self.lock().values().cloned().collect();
        rows.sort_by(|left, right| {
            right
                .observed_at_unix_ms
                .cmp(&left.observed_at_unix_ms)
                .then_with(|| right.id.cmp(&left.id))
        });
        rows.truncate(limit.min(MAX_TRADES));
        rows
    }

    pub fn recovery_status(&self) -> Option<&str> {
        self.recovery_error.as_deref()
    }

    fn ensure_recovered(&self) -> Result<()> {
        ensure!(
            self.recovery_error.is_none(),
            "{}",
            self.recovery_error.as_deref().unwrap_or_default()
        );
        Ok(())
    }

    fn persist(&self, trade: &PaperTrade) -> Result<()> {
        let Some(path) = &self.record_path else {
            return Ok(());
        };
        let parent = path.parent().context("paper record path has no parent")?;
        fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .with_context(|| format!("opening {}", path.display()))?;
        let mut line = serde_json::to_vec(trade)?;
        line.push(b'\n');
        file.write_all(&line)
            .with_context(|| format!("appending {}", path.display()))?;
        file.sync_data().context("syncing paper event")
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, PaperTrade>> {
        self.trades
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

impl PaperTrade {
    fn from_signal(signal: &Signal) -> Result<Self> {
        let target = positive_decimal(&signal.base_size, "signal.base_size")?;
        let mut trade = Self {
            id: format!("{}:{}", signal.observed_at_unix_ms, signal.route_key),
            signal_route_key: signal.route_key.clone(),
            lane: signal.lane.clone(),
            market: signal.market.clone(),
            settlement: signal.settlement,
            observed_at_unix_ms: signal.observed_at_unix_ms,
            updated_at_unix_ms: now_unix_ms(),
            quote_symbol: signal.quote_symbol.clone(),
            target_base: target.normalize().to_string(),
            quoted_gross_edge_quote: signal.gross_edge_quote.clone(),
            quoted_net_edge_quote: signal.net_edge_quote.clone(),
            buy_leg: paper_leg(signal, LegId::Buy)?,
            sell_leg: paper_leg(signal, LegId::Sell)?,
            unmatched_base: "0".to_owned(),
            fill_status: "observed_not_filled".to_owned(),
            funding_status: "unknown".to_owned(),
            funding_cashflow_quote: None,
            projected_funding_per_hour_quote: None,
            funding_events: Vec::new(),
            entry_cashflow_quote: None,
            mark_to_market_pnl_quote: None,
        };
        update_derived(&mut trade)?;
        Ok(trade)
    }

    fn leg(&self, id: LegId) -> &PaperLeg {
        match id {
            LegId::Buy => &self.buy_leg,
            LegId::Sell => &self.sell_leg,
        }
    }

    fn leg_mut(&mut self, id: LegId) -> &mut PaperLeg {
        match id {
            LegId::Buy => &mut self.buy_leg,
            LegId::Sell => &mut self.sell_leg,
        }
    }
}

fn paper_leg(signal: &Signal, id: LegId) -> Result<PaperLeg> {
    let (venue, observed_quote_amount) = match id {
        LegId::Buy => (&signal.buy_venue, &signal.buy_cost_quote),
        LegId::Sell => (&signal.sell_venue, &signal.sell_proceeds_quote),
    };
    let instrument = inferred_instrument(signal, venue);
    let detail = match id {
        LegId::Buy => signal.detail.pointer("/legs/buy_leg"),
        LegId::Sell => signal.detail.pointer("/legs/sell_leg"),
    };
    let target_base = if instrument == InstrumentKind::Perpetual {
        detail
            .and_then(|leg| leg.get("hedge_shares"))
            .and_then(Value::as_str)
            .unwrap_or(&signal.base_size)
    } else {
        &signal.base_size
    };
    let target = positive_decimal(target_base, "paper leg target_base")?;
    let market_base = positive_decimal(&signal.base_size, "signal.base_size")?;
    let base_factor = market_base
        .checked_div(target)
        .context("paper leg market-base conversion overflow")?;
    let funding_rate_hourly = detail
        .and_then(|leg| leg.get("funding_rate_hourly"))
        .and_then(Value::as_str)
        .map(|rate| decimal(rate, "funding_rate_hourly"))
        .transpose()?
        .map(|rate| rate.normalize().to_string());
    Ok(PaperLeg {
        id,
        venue: venue.clone(),
        side: id,
        instrument,
        market_base_per_leg_unit: base_factor.normalize().to_string(),
        target_base: target.normalize().to_string(),
        observed_quote_amount: observed_quote_amount.clone(),
        filled_base: "0".to_owned(),
        average_fill_price_quote: None,
        fees_quote: None,
        fill_status: "not_filled".to_owned(),
        funding_rate_hourly,
        projected_funding_per_hour_quote: None,
        fills: Vec::new(),
    })
}

fn inferred_instrument(signal: &Signal, venue: &str) -> InstrumentKind {
    let normalized = venue.to_ascii_lowercase();
    if normalized.contains("hyperliquid") || normalized.contains("perp") {
        return InstrumentKind::Perpetual;
    }
    if matches!(signal.lane.as_str(), "solana_cex_dex" | "rh_stocks") {
        return InstrumentKind::Spot;
    }
    signal
        .detail
        .get("instruments")
        .and_then(Value::as_object)
        .and_then(|instruments| instruments.get(venue))
        .and_then(Value::as_str)
        .map(|instrument| match instrument {
            "spot" => InstrumentKind::Spot,
            "perpetual" | "perp" => InstrumentKind::Perpetual,
            _ => InstrumentKind::Unknown,
        })
        .unwrap_or(InstrumentKind::Unknown)
}

fn update_derived(trade: &mut PaperTrade) -> Result<()> {
    update_leg(&mut trade.buy_leg)?;
    update_leg(&mut trade.sell_leg)?;
    let buy_filled = decimal(&trade.buy_leg.filled_base, "buy_leg.filled_base")?
        .checked_mul(decimal(
            &trade.buy_leg.market_base_per_leg_unit,
            "buy_leg base conversion",
        )?)
        .context("buy leg base conversion overflow")?;
    let sell_filled = decimal(&trade.sell_leg.filled_base, "sell_leg.filled_base")?
        .checked_mul(decimal(
            &trade.sell_leg.market_base_per_leg_unit,
            "sell_leg base conversion",
        )?)
        .context("sell leg base conversion overflow")?;
    trade.unmatched_base = buy_filled
        .checked_sub(sell_filled)
        .context("unmatched base calculation overflow")?
        .normalize()
        .to_string();
    trade.fill_status = if buy_filled.is_zero() && sell_filled.is_zero() {
        "observed_not_filled"
    } else if trade.buy_leg.fill_status == "complete" && trade.sell_leg.fill_status == "complete" {
        if buy_filled == sell_filled {
            "both_legs_filled"
        } else {
            "both_legs_filled_unbalanced"
        }
    } else {
        "partial_or_unbalanced"
    }
    .to_owned();

    let perpetuals = [&trade.buy_leg, &trade.sell_leg]
        .into_iter()
        .filter(|leg| leg.instrument == InstrumentKind::Perpetual)
        .count();
    trade.funding_status = if perpetuals == 0
        && trade.buy_leg.instrument == InstrumentKind::Spot
        && trade.sell_leg.instrument == InstrumentKind::Spot
    {
        "not_applicable"
    } else if trade.funding_events.is_empty() {
        "awaiting_events"
    } else {
        "reported"
    }
    .to_owned();
    trade.funding_cashflow_quote = if trade.funding_status == "not_applicable" {
        Some("0".to_owned())
    } else if trade.funding_events.is_empty() {
        None
    } else {
        Some(sum_values(
            trade
                .funding_events
                .iter()
                .map(|event| event.cashflow_quote.as_str()),
        )?)
    };
    trade.buy_leg.projected_funding_per_hour_quote =
        projected_leg_funding(&trade.buy_leg)?.map(|value| value.normalize().to_string());
    trade.sell_leg.projected_funding_per_hour_quote =
        projected_leg_funding(&trade.sell_leg)?.map(|value| value.normalize().to_string());
    trade.projected_funding_per_hour_quote = projected_leg_funding(&trade.buy_leg)?
        .zip(projected_leg_funding(&trade.sell_leg)?)
        .and_then(|(buy, sell)| buy.checked_add(sell))
        .map(|value| value.normalize().to_string());

    let entry_cashflow =
        leg_cashflow(&trade.buy_leg, true)?.zip(leg_cashflow(&trade.sell_leg, false)?);
    let funding = trade
        .funding_cashflow_quote
        .as_deref()
        .map(|value| decimal(value, "funding_cashflow_quote"))
        .transpose()?;
    trade.entry_cashflow_quote = entry_cashflow
        .zip(funding)
        .map(|(cashflow, funding)| {
            cashflow
                .0
                .checked_add(cashflow.1)
                .and_then(|total| total.checked_add(funding))
                .context("paper entry cashflow overflow")
                .map(|total| total.normalize().to_string())
        })
        .transpose()?;
    // There are no close quotes in a route observation, so never manufacture P&L.
    trade.mark_to_market_pnl_quote = None;
    Ok(())
}

fn update_leg(leg: &mut PaperLeg) -> Result<()> {
    let target = decimal(&leg.target_base, "leg.target_base")?;
    let filled = leg.fills.iter().try_fold(Decimal::ZERO, |total, fill| {
        total
            .checked_add(decimal(&fill.quantity_base, "fill.quantity_base")?)
            .context("paper filled size overflow")
    })?;
    let notional = leg.fills.iter().try_fold(Decimal::ZERO, |total, fill| {
        let quantity = decimal(&fill.quantity_base, "fill.quantity_base")?;
        let price = decimal(&fill.price_quote, "fill.price_quote")?;
        let level_notional = quantity
            .checked_mul(price)
            .context("paper fill notional overflow")?;
        total
            .checked_add(level_notional)
            .context("paper leg notional overflow")
    })?;
    leg.filled_base = filled.normalize().to_string();
    leg.average_fill_price_quote = if filled.is_zero() {
        None
    } else {
        Some(
            notional
                .checked_div(filled)
                .context("paper average price calculation failed")?
                .normalize()
                .to_string(),
        )
    };
    leg.fees_quote =
        if leg.fills.is_empty() || leg.fills.iter().any(|fill| fill.fee_quote.is_none()) {
            None
        } else {
            Some(sum_values(
                leg.fills
                    .iter()
                    .filter_map(|fill| fill.fee_quote.as_deref()),
            )?)
        };
    leg.fill_status = if filled.is_zero() {
        "not_filled"
    } else if filled == target {
        "complete"
    } else {
        "partial"
    }
    .to_owned();
    Ok(())
}

/// Positive exchange funding rates mean longs pay and shorts receive. This is
/// a current-rate projection on reported filled notional, not an accrued event.
fn projected_leg_funding(leg: &PaperLeg) -> Result<Option<Decimal>> {
    match leg.instrument {
        InstrumentKind::Spot => return Ok(Some(Decimal::ZERO)),
        InstrumentKind::Unknown => return Ok(None),
        InstrumentKind::Perpetual => {}
    }
    let filled = decimal(&leg.filled_base, "leg.filled_base")?;
    if filled.is_zero() {
        return Ok(Some(Decimal::ZERO));
    }
    let Some(rate) = leg.funding_rate_hourly.as_deref() else {
        return Ok(None);
    };
    let rate = decimal(rate, "funding_rate_hourly")?;
    let notional = leg.fills.iter().try_fold(Decimal::ZERO, |total, fill| {
        let fill_notional = decimal(&fill.quantity_base, "fill.quantity_base")?
            .checked_mul(decimal(&fill.price_quote, "fill.price_quote")?)
            .context("paper fill notional overflow")?;
        total
            .checked_add(fill_notional)
            .context("paper leg notional overflow")
    })?;
    let signed = if leg.side == LegId::Buy { -rate } else { rate };
    Ok(Some(
        notional
            .checked_mul(signed)
            .context("paper funding projection overflow")?
            .normalize(),
    ))
}

/// Cashflow from this leg's fills, including fee only when every fill has one.
fn leg_cashflow(leg: &PaperLeg, is_buy: bool) -> Result<Option<Decimal>> {
    if leg.fills.is_empty() || leg.fees_quote.is_none() {
        return Ok(None);
    }
    let notional = leg.fills.iter().try_fold(Decimal::ZERO, |total, fill| {
        let fill_notional = decimal(&fill.quantity_base, "fill.quantity_base")?
            .checked_mul(decimal(&fill.price_quote, "fill.price_quote")?)
            .context("paper fill notional overflow")?;
        total
            .checked_add(fill_notional)
            .context("paper leg notional overflow")
    })?;
    let fee = decimal(
        leg.fees_quote.as_deref().unwrap_or_default(),
        "leg.fees_quote",
    )?;
    Ok(Some(if is_buy {
        Decimal::ZERO
            .checked_sub(
                notional
                    .checked_add(fee)
                    .context("paper buy cashflow overflow")?,
            )
            .context("paper buy cashflow overflow")?
    } else {
        notional
            .checked_sub(fee)
            .context("paper sell cashflow overflow")?
    }))
}

fn sum_values<'a>(mut values: impl Iterator<Item = &'a str>) -> Result<String> {
    let sum = values.try_fold(Decimal::ZERO, |total, value| {
        total
            .checked_add(decimal(value, "amount")?)
            .context("paper amount sum overflow")
    })?;
    Ok(sum.normalize().to_string())
}

fn decimal(value: &str, name: &str) -> Result<Decimal> {
    Decimal::from_str(value).with_context(|| format!("{name} must be a decimal number"))
}

fn positive_decimal(value: &str, name: &str) -> Result<Decimal> {
    let number = decimal(value, name)?;
    ensure!(number > Decimal::ZERO, "{name} must be greater than zero");
    Ok(number)
}

fn nonnegative_decimal(value: &str, name: &str) -> Result<Decimal> {
    let number = decimal(value, name)?;
    ensure!(number >= Decimal::ZERO, "{name} must not be negative");
    Ok(number)
}

fn optional_decimal(value: Option<&str>, name: &str) -> Result<Option<Decimal>> {
    value.map(|value| decimal(value, name)).transpose()
}

fn trim(trades: &mut HashMap<String, PaperTrade>) {
    let candidates = trades
        .values()
        .filter(|trade| {
            trade.buy_leg.fills.is_empty()
                && trade.sell_leg.fills.is_empty()
                && trade.funding_events.is_empty()
        })
        .count();
    if candidates <= MAX_TRADES {
        return;
    }
    let mut ids: Vec<_> = trades
        .values()
        .filter(|trade| {
            trade.buy_leg.fills.is_empty()
                && trade.sell_leg.fills.is_empty()
                && trade.funding_events.is_empty()
        })
        .map(|trade| (trade.observed_at_unix_ms, trade.id.clone()))
        .collect();
    ids.sort_unstable();
    for (_, id) in ids.into_iter().take(candidates - MAX_TRADES) {
        trades.remove(&id);
    }
}

fn load_trades(path: &Path) -> Result<HashMap<String, PaperTrade>> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(HashMap::new()),
        Err(error) => return Err(error).with_context(|| format!("reading {}", path.display())),
    };
    // Fail closed even on a torn tail: preserve evidence for deliberate recovery.
    ensure!(
        bytes.is_empty() || bytes.ends_with(b"\n"),
        "incomplete paper ledger tail in {}",
        path.display()
    );
    let mut trades = HashMap::new();
    for (index, line) in bytes
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
        .enumerate()
    {
        let trade: PaperTrade = serde_json::from_slice(line).with_context(|| {
            format!("invalid paper record {} line {}", path.display(), index + 1)
        })?;
        trades.insert(trade.id.clone(), trade);
    }
    trim(&mut trades);
    Ok(trades)
}

#[cfg(test)]
#[path = "paper_tests.rs"]
mod tests;
