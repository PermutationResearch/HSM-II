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
    io::{BufRead, BufReader, Write},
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
}

impl PaperLedger {
    pub fn new(record_dir: Option<&Path>) -> Self {
        let record_path = record_dir.map(|dir| dir.join("paper-trades.jsonl"));
        let trades = record_path.as_deref().map(load_trades).unwrap_or_default();
        Self {
            trades: Mutex::new(trades),
            record_path,
        }
    }

    /// Opens an observed candidate. Its quoted size and edge are not fills.
    pub fn observe(&self, signal: &Signal) -> Result<()> {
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
        let mut trades = self.lock();
        let previous = trades
            .get(&request.trade_id)
            .cloned()
            .with_context(|| format!("paper trade {} not found", request.trade_id))?;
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
        let mut trades = self.lock();
        let previous = trades
            .get(&request.trade_id)
            .cloned()
            .with_context(|| format!("paper trade {} not found", request.trade_id))?;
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
            .with_context(|| format!("appending {}", path.display()))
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

fn trim(trades: &mut HashMap<String, PaperTrade>) {
    if trades.len() <= MAX_TRADES {
        return;
    }
    let mut ids: Vec<_> = trades
        .values()
        .map(|trade| (trade.observed_at_unix_ms, trade.id.clone()))
        .collect();
    ids.sort_unstable();
    for (_, id) in ids.into_iter().take(trades.len() - MAX_TRADES) {
        trades.remove(&id);
    }
}

fn load_trades(path: &Path) -> HashMap<String, PaperTrade> {
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return HashMap::new(),
        Err(error) => {
            eprintln!("paper ledger could not open {}: {error}", path.display());
            return HashMap::new();
        }
    };
    let mut trades = HashMap::new();
    for (index, line) in BufReader::new(file).lines().enumerate() {
        match line.map_err(anyhow::Error::from).and_then(|line| {
            serde_json::from_str::<PaperTrade>(&line).context("invalid paper record")
        }) {
            Ok(trade) => {
                trades.insert(trade.id.clone(), trade);
            }
            Err(error) => eprintln!(
                "paper ledger skipped {} line {}: {error:#}",
                path.display(),
                index + 1
            ),
        }
    }
    trim(&mut trades);
    trades
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn spot_signal() -> Signal {
        Signal {
            observed_at_unix_ms: 1_800_000_000_000,
            lane: "solana_cex_dex".to_owned(),
            market: "SOL_USDC".to_owned(),
            route_key: "SOL_USDC:pool:meteora_buy_backpack_sell:10".to_owned(),
            buy_venue: "meteora:pool".to_owned(),
            sell_venue: "backpack".to_owned(),
            settlement: Settlement::PrefundedTwoLeg,
            base_size: "10".to_owned(),
            quote_symbol: "USDC".to_owned(),
            buy_cost_quote: "1500".to_owned(),
            sell_proceeds_quote: "1510".to_owned(),
            gross_edge_quote: "10".to_owned(),
            gross_edge_bps: "66.67".to_owned(),
            net_edge_quote: None,
            status: "indicative".to_owned(),
            max_data_age_ms: Some(100),
            agent_assessment: None,
            detail: json!({}),
        }
    }

    #[test]
    fn signal_creates_candidate_without_claiming_a_fill_or_known_fees() {
        let ledger = PaperLedger::new(None);
        ledger.observe(&spot_signal()).unwrap();
        let trade = ledger.trades(1).pop().unwrap();
        assert_eq!(trade.fill_status, "observed_not_filled");
        assert_eq!(trade.buy_leg.filled_base, "0");
        assert_eq!(trade.sell_leg.filled_base, "0");
        assert_eq!(trade.funding_status, "not_applicable");
        assert_eq!(trade.funding_cashflow_quote.as_deref(), Some("0"));
        assert_eq!(trade.quoted_net_edge_quote, None);
        assert_eq!(trade.entry_cashflow_quote, None);
    }

    #[test]
    fn partial_fills_keep_legs_separate_and_expose_unmatched_inventory() {
        let ledger = PaperLedger::new(None);
        ledger.observe(&spot_signal()).unwrap();
        let trade_id = ledger.trades(1)[0].id.clone();
        let after_buy = ledger
            .record_fill(PaperFillRequest {
                trade_id: trade_id.clone(),
                leg_id: LegId::Buy,
                quantity_base: "6".to_owned(),
                price_quote: "150".to_owned(),
                fee_quote: Some("0.2".to_owned()),
                reported_at_unix_ms: Some(1_800_000_000_001),
                source: Some("simulator".to_owned()),
            })
            .unwrap();
        assert_eq!(after_buy.buy_leg.fill_status, "partial");
        assert_eq!(after_buy.sell_leg.fill_status, "not_filled");
        assert_eq!(after_buy.unmatched_base, "6");
        let after_sell = ledger
            .record_fill(PaperFillRequest {
                trade_id,
                leg_id: LegId::Sell,
                quantity_base: "4".to_owned(),
                price_quote: "151".to_owned(),
                fee_quote: None,
                reported_at_unix_ms: Some(1_800_000_000_002),
                source: Some("simulator".to_owned()),
            })
            .unwrap();
        assert_eq!(after_sell.unmatched_base, "2");
        assert_eq!(after_sell.fill_status, "partial_or_unbalanced");
        assert_eq!(
            after_sell.buy_leg.average_fill_price_quote.as_deref(),
            Some("150")
        );
        assert_eq!(after_sell.buy_leg.fees_quote.as_deref(), Some("0.2"));
        assert_eq!(after_sell.sell_leg.fees_quote, None);
        assert_eq!(after_sell.entry_cashflow_quote, None);
        assert_eq!(after_sell.mark_to_market_pnl_quote, None);
    }

    #[test]
    fn spot_leg_rejects_funding_and_perpetual_cashflow_is_signed() {
        let ledger = PaperLedger::new(None);
        ledger.observe(&spot_signal()).unwrap();
        let trade_id = ledger.trades(1)[0].id.clone();
        let error = ledger
            .record_funding(PaperFundingRequest {
                trade_id,
                leg_id: LegId::Sell,
                cashflow_quote: "0.25".to_owned(),
                funding_rate: None,
                reported_at_unix_ms: None,
                source: None,
            })
            .unwrap_err();
        assert!(error
            .to_string()
            .contains("only accepted for a leg identified as perpetual"));
    }

    #[test]
    fn perp_fills_convert_back_to_market_units_and_project_current_funding() {
        let mut signal = spot_signal();
        signal.lane = "rh_stocks".to_owned();
        signal.market = "AAPL".to_owned();
        signal.settlement = Settlement::BasisHedge;
        signal.base_size = "2".to_owned();
        signal.buy_venue = "robinhood:v4:aapl".to_owned();
        signal.sell_venue = "hyperliquid:xyz:AAPL".to_owned();
        signal.detail = json!({
            "legs": {
                "buy_leg": {"pool": "pool"},
                "sell_leg": {"hedge_shares": "4", "funding_rate_hourly": "0.001"}
            }
        });
        let ledger = PaperLedger::new(None);
        ledger.observe(&signal).unwrap();
        let trade_id = ledger.trades(1)[0].id.clone();
        let trade = ledger
            .record_fill(PaperFillRequest {
                trade_id: trade_id.clone(),
                leg_id: LegId::Sell,
                quantity_base: "2".to_owned(),
                price_quote: "100".to_owned(),
                fee_quote: Some("0.1".to_owned()),
                reported_at_unix_ms: None,
                source: None,
            })
            .unwrap();
        assert_eq!(trade.sell_leg.target_base, "4");
        assert_eq!(trade.unmatched_base, "-1");
        assert_eq!(
            trade.projected_funding_per_hour_quote.as_deref(),
            Some("0.2"),
            "positive funding is received by the short at the reported hourly rate"
        );
        let trade = ledger
            .record_funding(PaperFundingRequest {
                trade_id,
                leg_id: LegId::Sell,
                cashflow_quote: "0.15".to_owned(),
                funding_rate: Some("0.001".to_owned()),
                reported_at_unix_ms: Some(1_800_000_003_600),
                source: Some("venue_funding".to_owned()),
            })
            .unwrap();
        assert_eq!(trade.funding_status, "reported");
        assert_eq!(trade.funding_cashflow_quote.as_deref(), Some("0.15"));
    }
}
