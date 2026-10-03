use crate::{
    backpack::Book,
    config::{from_raw_amount, parse_nonnegative, to_raw_amount, AppConfig, MarketConfig},
    meteora::{DlmmPoolState, PoolQuote},
    radar::{Settlement, Signal},
    sizing::best_size,
};
use anyhow::{Context, Result};
use rust_decimal::{prelude::ToPrimitive, Decimal, RoundingStrategy};
use serde::Serialize;
use serde_json::json;
use std::{
    str::FromStr,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

#[derive(Debug, Serialize)]
pub struct Opportunity {
    pub observed_at_unix_ms: u64,
    pub market: String,
    pub pool: String,
    pub direction: String,
    pub base_size: String,
    pub cex_quote_amount: String,
    pub meteora_quote_amount: String,
    pub gross_edge_quote: String,
    pub backpack_taker_fee_bps: Option<String>,
    pub backpack_taker_fee_quote: Option<String>,
    pub meteora_pool_fee_raw: u64,
    pub meteora_pool_fee_token: String,
    pub meteora_protocol_fee_raw: u64,
    pub solana_network_fee_quote: Option<String>,
    pub priority_fee_quote: Option<String>,
    pub tip_quote: Option<String>,
    pub safety_buffer_quote: Option<String>,
    pub edge_after_known_costs_and_safety_quote: String,
    pub net_profit_quote: Option<String>,
    pub break_even_backpack_taker_fee_bps: Option<String>,
    pub profitability_status: String,
    /// `fixed` (configured size) or `searched` (edge-maximizing size).
    pub size_source: String,
    pub backpack_update_id: u64,
    pub solana_slot: u64,
    pub backpack_book_age_ms: u64,
    pub solana_state_age_ms: u64,
    #[serde(skip)]
    pub candidate_key: String,
    #[serde(skip)]
    pub fingerprint: String,
}

pub fn scan_market(
    config: &AppConfig,
    market: &MarketConfig,
    book: &Book,
    pools: &[Arc<DlmmPoolState>],
) -> Result<Vec<Opportunity>> {
    if !book.is_fresh(Duration::from_millis(config.scanner.book_max_age_ms)) {
        return Ok(Vec::new());
    }
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis() as u64;
    let book_age_ms = book.last_event_at.elapsed().as_millis() as u64;
    let taker_fee_bps = config
        .backpack
        .taker_fee_bps
        .as_deref()
        .map(|value| parse_nonnegative(value, "backpack.taker_fee_bps"))
        .transpose()?;
    let network_cost = optional_cost_in_quote_raw(
        config.costs.network_fee_quote.as_deref(),
        market.quote_decimals,
    )?;
    let priority_cost = optional_cost_in_quote_raw(
        config.costs.priority_fee_quote.as_deref(),
        market.quote_decimals,
    )?;
    let tip_cost =
        optional_cost_in_quote_raw(config.costs.tip_quote.as_deref(), market.quote_decimals)?;
    let safety_cost = optional_cost_in_quote_raw(
        config.costs.safety_buffer_quote.as_deref(),
        market.quote_decimals,
    )?;
    let minimum_profit = optional_cost_in_quote_raw(
        config.costs.minimum_profit_quote.as_deref(),
        market.quote_decimals,
    )?
    .unwrap_or_default();
    let known_cost_and_safety = [network_cost, priority_cost, tip_cost, safety_cost]
        .into_iter()
        .flatten()
        .try_fold(0_u64, u64::checked_add)
        .context("configured quote-denominated costs overflow")?;
    let total_cost_and_safety = if [network_cost, priority_cost, tip_cost, safety_cost]
        .into_iter()
        .all(|cost| cost.is_some())
    {
        Some(known_cost_and_safety)
    } else {
        None
    };
    let transaction_costs = [network_cost, priority_cost, tip_cost]
        .into_iter()
        .flatten()
        .try_fold(0_u64, u64::checked_add)
        .context("configured transaction costs overflow")?;
    let transaction_costs = [network_cost, priority_cost, tip_cost]
        .into_iter()
        .all(|cost| cost.is_some())
        .then_some(transaction_costs);
    let mut opportunities = Vec::new();

    for pool in pools {
        let state_age_ms = pool.observed_at.elapsed().as_millis() as u64;
        if state_age_ms > config.solana.state_max_age_ms {
            continue;
        }
        let fixed_sizes = market
            .trade_sizes_base
            .iter()
            .map(|size| {
                let base_size = Decimal::from_str(size).context("parsing trade size")?;
                to_raw_amount(base_size, market.base_decimals)
                    .context("trade size does not fit token precision or raw u64")
            })
            .collect::<Result<Vec<u64>>>()?;
        let cex_fee = |notional: u64| {
            taker_fee_bps
                .map(|fee_bps| fee_for_notional(notional, fee_bps).unwrap_or(u64::MAX))
                .unwrap_or_default()
        };
        // Buy base from the DLMM with an exact-output quote, then sell that base into Backpack bids.
        let dex_buy_edge = |base_raw: u64| {
            let dex_buy = pool.quote_quote_to_base(base_raw).ok()?;
            let cex_sale = walk_book(&book.bids, base_raw, market, false)?;
            Some(i128::from(cex_sale) - i128::from(dex_buy.amount) - i128::from(cex_fee(cex_sale)))
        };
        // Buy base from Backpack asks, then sell it into the DLMM with an exact-input quote.
        let cex_buy_edge = |base_raw: u64| {
            let cex_purchase = walk_book(&book.asks, base_raw, market, true)?;
            let dex_sale = pool.quote_base_to_quote(base_raw).ok()?;
            Some(
                i128::from(dex_sale.amount)
                    - i128::from(cex_purchase)
                    - i128::from(cex_fee(cex_purchase)),
            )
        };
        let mut plans: Vec<(bool, u64, &str)> = Vec::new();
        for &base_raw in &fixed_sizes {
            plans.push((true, base_raw, "fixed"));
            plans.push((false, base_raw, "fixed"));
        }
        if let Some(search) = &market.size_search {
            let lo = to_raw_amount(
                parse_nonnegative(&search.min_base, "size_search.min_base")?,
                market.base_decimals,
            )
            .context("size_search.min_base precision")?;
            let hi = to_raw_amount(
                parse_nonnegative(&search.max_base, "size_search.max_base")?,
                market.base_decimals,
            )
            .context("size_search.max_base precision")?;
            let searched = [
                (true, &dex_buy_edge as &dyn Fn(u64) -> Option<i128>),
                (false, &cex_buy_edge as &dyn Fn(u64) -> Option<i128>),
            ]
            .into_iter()
            .filter_map(|(dex_is_buy, edge)| {
                let (base_raw, value) = best_size(lo, hi, search.grid_points, edge)?;
                (value > 0 && !fixed_sizes.contains(&base_raw))
                    .then_some((dex_is_buy, base_raw, "searched"))
            });
            plans.extend(searched);
        }
        for (dex_is_buy, base_raw, size_source) in plans {
            let legs = if dex_is_buy {
                pool.quote_quote_to_base(base_raw)
                    .ok()
                    .zip(walk_book(&book.bids, base_raw, market, false))
            } else {
                pool.quote_base_to_quote(base_raw)
                    .ok()
                    .zip(walk_book(&book.asks, base_raw, market, true))
            };
            let Some((pool_quote, cex_quote)) = legs else {
                continue;
            };
            let direction = if dex_is_buy {
                "meteora_buy_backpack_sell"
            } else {
                "backpack_buy_meteora_sell"
            };
            if let Some(mut candidate) = make_candidate(
                market,
                pool,
                direction,
                base_raw,
                pool_quote,
                cex_quote,
                dex_is_buy,
                taker_fee_bps,
                known_cost_and_safety,
                total_cost_and_safety,
                transaction_costs,
                network_cost,
                priority_cost,
                tip_cost,
                safety_cost,
                minimum_profit,
                book.last_update_id,
                book_age_ms,
                state_age_ms,
                now,
            )? {
                candidate.size_source = size_source.to_owned();
                opportunities.push(candidate);
            }
        }
    }
    Ok(opportunities)
}

impl Opportunity {
    /// Venue-neutral form for the radar. Backpack and Solana legs settle
    /// independently, so every route in this lane is a prefunded two-leg route.
    pub fn to_signal(&self, quote_symbol: &str) -> Result<Signal> {
        let meteora = format!("meteora:{}", short_address(&self.pool));
        let (buy_venue, sell_venue, buy_cost, sell_proceeds) =
            if self.direction == "meteora_buy_backpack_sell" {
                (
                    meteora,
                    "backpack".to_owned(),
                    &self.meteora_quote_amount,
                    &self.cex_quote_amount,
                )
            } else {
                (
                    "backpack".to_owned(),
                    meteora,
                    &self.cex_quote_amount,
                    &self.meteora_quote_amount,
                )
            };
        let buy_cost_value = Decimal::from_str(buy_cost).context("parsing buy cost")?;
        let gross = Decimal::from_str(&self.gross_edge_quote).context("parsing gross edge")?;
        let gross_bps = if buy_cost_value.is_zero() {
            Decimal::ZERO
        } else {
            (gross / buy_cost_value * Decimal::from(10_000)).round_dp(2)
        };
        let mut detail = serde_json::to_value(self).context("serializing opportunity detail")?;
        detail["economics"] = json!({
            "gross_edge_definition": "quoted Backpack proceeds minus quoted DLMM input or proceeds; DLMM pool/protocol swap fees are already reflected in the exact-input/exact-output quote",
            "net_edge_definition": "gross edge less configured Backpack taker fee and configured Solana network, priority, and tip costs",
            "safety_buffer_quote_is_direct_cost": false,
            "safety_buffer_role": "required headroom for route selection; excluded from net_profit_quote",
            "excluded_costs": [
                "future close or unwind fees on either venue",
                "future Backpack↔Solana inventory rebalance or withdrawal costs",
                "inventory opportunity cost and independent-leg partial-fill risk"
            ],
        });
        Ok(Signal {
            observed_at_unix_ms: self.observed_at_unix_ms,
            lane: LANE.to_owned(),
            market: self.market.clone(),
            route_key: self.candidate_key.clone(),
            buy_venue,
            sell_venue,
            settlement: Settlement::PrefundedTwoLeg,
            base_size: self.base_size.clone(),
            quote_symbol: quote_symbol.to_owned(),
            buy_cost_quote: buy_cost.clone(),
            sell_proceeds_quote: sell_proceeds.clone(),
            gross_edge_quote: self.gross_edge_quote.clone(),
            gross_edge_bps: gross_bps.normalize().to_string(),
            net_edge_quote: self.net_profit_quote.clone(),
            status: self.profitability_status.clone(),
            max_data_age_ms: Some(self.backpack_book_age_ms.max(self.solana_state_age_ms)),
            agent_assessment: None,
            detail,
        })
    }
}

pub const LANE: &str = "solana_cex_dex";

fn clears_cost_and_safety_hurdle(
    gross_edge: i128,
    known_cost_and_safety: u64,
    cex_fee: Option<u64>,
    minimum_profit: u64,
) -> bool {
    let remaining =
        gross_edge - i128::from(known_cost_and_safety) - i128::from(cex_fee.unwrap_or_default());
    remaining > 0 && remaining >= i128::from(minimum_profit)
}

fn net_after_modeled_costs(
    gross_edge: i128,
    cex_fee: Option<u64>,
    transaction_costs: Option<u64>,
) -> Option<i128> {
    Some(gross_edge - i128::from(cex_fee?) - i128::from(transaction_costs?))
}

fn short_address(address: &str) -> String {
    if address.len() > 10 {
        format!("{}…{}", &address[..4], &address[address.len() - 4..])
    } else {
        address.to_owned()
    }
}

#[allow(clippy::too_many_arguments)]
fn make_candidate(
    market: &MarketConfig,
    pool: &DlmmPoolState,
    direction: &str,
    base_raw: u64,
    pool_quote: PoolQuote,
    cex_quote_raw: u64,
    dex_is_buy: bool,
    taker_fee_bps: Option<Decimal>,
    known_cost_and_safety: u64,
    total_cost_and_safety: Option<u64>,
    transaction_costs: Option<u64>,
    network_cost: Option<u64>,
    priority_cost: Option<u64>,
    tip_cost: Option<u64>,
    safety_cost: Option<u64>,
    minimum_profit: u64,
    book_update_id: u64,
    book_age_ms: u64,
    pool_age_ms: u64,
    observed_at_unix_ms: u64,
) -> Result<Option<Opportunity>> {
    let cex_fee = taker_fee_bps
        .map(|fee_bps| fee_for_notional(cex_quote_raw, fee_bps))
        .transpose()?;
    let gross_edge = if dex_is_buy {
        i128::from(cex_quote_raw) - i128::from(pool_quote.amount)
    } else {
        i128::from(pool_quote.amount) - i128::from(cex_quote_raw)
    };
    let profit_after_known_costs_and_safety =
        gross_edge - i128::from(known_cost_and_safety) - i128::from(cex_fee.unwrap_or_default());
    if !clears_cost_and_safety_hurdle(gross_edge, known_cost_and_safety, cex_fee, minimum_profit) {
        return Ok(None);
    }
    // The safety buffer is a required headroom, not an expense. Keep it in
    // candidate gating, but do not subtract it from the reported net profit.
    let net_profit = net_after_modeled_costs(gross_edge, cex_fee, transaction_costs);
    if net_profit.is_some_and(|profit| profit <= 0 || profit < i128::from(minimum_profit)) {
        return Ok(None);
    }
    let fee_token = if pool_quote.fee_is_in_input_token {
        if dex_is_buy {
            market.quote_symbol.as_str()
        } else {
            market.base_symbol.as_str()
        }
    } else if dex_is_buy {
        market.base_symbol.as_str()
    } else {
        market.quote_symbol.as_str()
    };
    let cex_amount = from_raw_amount(cex_quote_raw, market.quote_decimals);
    let dex_amount = from_raw_amount(pool_quote.amount, market.quote_decimals);
    let gross_edge_decimal = Decimal::from_i128_with_scale(gross_edge, 0)
        / Decimal::from(10_u64.pow(market.quote_decimals.into()));
    let fee = cex_fee.map(|fee| from_raw_amount(fee, market.quote_decimals));
    let network = network_cost.map(|cost| from_raw_amount(cost, market.quote_decimals));
    let priority = priority_cost.map(|cost| from_raw_amount(cost, market.quote_decimals));
    let tip = tip_cost.map(|cost| from_raw_amount(cost, market.quote_decimals));
    let safety = safety_cost.map(|cost| from_raw_amount(cost, market.quote_decimals));
    let candidate_key = format!(
        "{}:{}:{}:{}",
        market.symbol, pool.pool_address, direction, base_raw
    );
    let fingerprint = format!(
        "{}:{}:{}:{}:{:?}:{:?}",
        book_update_id, pool.rpc_slot, cex_quote_raw, pool_quote.amount, cex_fee, net_profit
    );
    let break_even_fee = total_cost_and_safety.and_then(|cost_and_safety| {
        let margin = gross_edge - i128::from(cost_and_safety);
        if margin <= 0 {
            return None;
        }
        (Decimal::from_i128_with_scale(margin, 0)
            .checked_div(Decimal::from(cex_quote_raw))?
            .checked_mul(Decimal::from(10_000)))
        .map(|bps| bps.normalize().to_string())
    });
    let net_profit_decimal = net_profit.map(|profit| {
        Decimal::from_i128_with_scale(profit, 0)
            / Decimal::from(10_u64.pow(market.quote_decimals.into()))
    });
    let profitability_status = if net_profit.is_some() {
        "estimated_after_configured_fees_and_costs"
    } else if break_even_fee.is_some() {
        "break_even_fee_available_costs_configured"
    } else {
        "indicative_gross_edge_missing_fee_or_costs"
    };
    Ok(Some(Opportunity {
        observed_at_unix_ms,
        market: market.symbol.clone(),
        pool: pool.pool_address.to_string(),
        direction: direction.to_owned(),
        base_size: from_raw_amount(base_raw, market.base_decimals)
            .normalize()
            .to_string(),
        cex_quote_amount: cex_amount.normalize().to_string(),
        meteora_quote_amount: dex_amount.normalize().to_string(),
        gross_edge_quote: gross_edge_decimal.normalize().to_string(),
        backpack_taker_fee_bps: taker_fee_bps.map(|fee| fee.normalize().to_string()),
        backpack_taker_fee_quote: fee.map(|fee| fee.normalize().to_string()),
        meteora_pool_fee_raw: pool_quote.pool_fee_raw,
        meteora_pool_fee_token: fee_token.to_owned(),
        meteora_protocol_fee_raw: pool_quote.protocol_fee_raw,
        solana_network_fee_quote: network.map(|cost| cost.normalize().to_string()),
        priority_fee_quote: priority.map(|cost| cost.normalize().to_string()),
        tip_quote: tip.map(|cost| cost.normalize().to_string()),
        safety_buffer_quote: safety.map(|cost| cost.normalize().to_string()),
        edge_after_known_costs_and_safety_quote: from_raw_amount(
            u64::try_from(profit_after_known_costs_and_safety)
                .context("profit after known costs and safety does not fit quote token amount")?,
            market.quote_decimals,
        )
        .normalize()
        .to_string(),
        net_profit_quote: net_profit_decimal.map(|profit| profit.normalize().to_string()),
        break_even_backpack_taker_fee_bps: break_even_fee,
        profitability_status: profitability_status.to_owned(),
        size_source: "fixed".to_owned(),
        backpack_update_id: book_update_id,
        solana_slot: pool.rpc_slot,
        backpack_book_age_ms: book_age_ms,
        solana_state_age_ms: pool_age_ms,
        candidate_key,
        fingerprint,
    }))
}

fn walk_book(
    side: &std::collections::BTreeMap<Decimal, u64>,
    requested_base_raw: u64,
    market: &MarketConfig,
    is_buy: bool,
) -> Option<u64> {
    let mut remaining = requested_base_raw;
    let mut quote_raw_total = 0_u64;
    let levels: Box<dyn Iterator<Item = (&Decimal, &u64)> + '_> = if is_buy {
        Box::new(side.iter())
    } else {
        Box::new(side.iter().rev())
    };
    for (price, available) in levels {
        if remaining == 0 {
            break;
        }
        let filled = remaining.min(*available);
        let rounding = if is_buy {
            RoundingStrategy::ToPositiveInfinity
        } else {
            RoundingStrategy::ToNegativeInfinity
        };
        let quote_for_level = quote_raw_from_price(*price, filled, market, rounding)?;
        quote_raw_total = quote_raw_total.checked_add(quote_for_level)?;
        remaining -= filled;
    }
    (remaining == 0).then_some(quote_raw_total)
}

fn quote_raw_from_price(
    price: Decimal,
    base_raw: u64,
    market: &MarketConfig,
    rounding: RoundingStrategy,
) -> Option<u64> {
    let quote_scale = Decimal::from(10_u64.checked_pow(market.quote_decimals.into())?);
    let base_scale = Decimal::from(10_u64.checked_pow(market.base_decimals.into())?);
    let value = Decimal::from(base_raw)
        .checked_mul(price)?
        .checked_mul(quote_scale)?
        .checked_div(base_scale)?
        .round_dp_with_strategy(0, rounding);
    value.to_u64()
}

fn fee_for_notional(notional_raw: u64, fee_bps: Decimal) -> Result<u64> {
    let fee = Decimal::from(notional_raw)
        .checked_mul(fee_bps)
        .context("Backpack fee multiplication overflow")?
        .checked_div(Decimal::from(10_000))
        .context("Backpack fee division failed")?
        .round_dp_with_strategy(0, RoundingStrategy::ToPositiveInfinity);
    fee.to_u64()
        .context("Backpack fee does not fit raw quote amount")
}

fn cost_in_quote_raw(amount: &str, quote_decimals: u8) -> Result<u64> {
    let decimal = parse_nonnegative(amount, "quote-denominated cost")?;
    let raw = decimal
        .checked_mul(Decimal::from(10_u64.pow(quote_decimals.into())))
        .context("quote-denominated cost multiplication overflow")?
        .round_dp_with_strategy(0, RoundingStrategy::ToPositiveInfinity);
    raw.to_u64()
        .context("quote-denominated cost does not fit raw token amount")
}

fn optional_cost_in_quote_raw(amount: Option<&str>, quote_decimals: u8) -> Result<Option<u64>> {
    amount
        .map(|amount| cost_in_quote_raw(amount, quote_decimals))
        .transpose()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safety_buffer_is_a_hurdle_not_a_paid_cost() {
        let gross = 1_000_i128;
        let cex_fee = Some(50);
        let transaction_costs = Some(100);
        let known_cost_and_safety = 100 + 200;

        assert!(clears_cost_and_safety_hurdle(
            gross,
            known_cost_and_safety,
            cex_fee,
            0,
        ));
        assert_eq!(
            net_after_modeled_costs(gross, cex_fee, transaction_costs),
            Some(850),
            "known fees produce a net even when no safety buffer is configured"
        );
        assert!(!clears_cost_and_safety_hurdle(
            gross,
            known_cost_and_safety,
            cex_fee,
            700,
        ));
        assert_eq!(
            net_after_modeled_costs(gross, cex_fee, None),
            None,
            "incomplete paid-cost inputs never yield a net estimate"
        );
    }
}
