//! Unified strategy view: every strategy the engine can run reports one live
//! snapshot — what it would earn now, how much size that holds for, what it
//! depends on, and what can go wrong — so they can be compared side by side.
//!
//! Snapshots are read-only estimates from live data. Nothing here allocates
//! capital or sends orders.

use serde::Serialize;
use serde_json::Value;
use std::{collections::BTreeMap, sync::Mutex};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StrategyKind {
    /// Earns a yield over time (staking, funding, carry).
    Carry,
    /// Captures a price gap now (atomic or two-leg).
    Arbitrage,
    /// Earns spread by quoting (paper today).
    MarketMaking,
    /// Earns a levered yield by borrowing against a position (LST loops).
    Leverage,
}

#[derive(Debug, Clone, Serialize)]
pub struct StrategySnapshot {
    pub id: String,
    pub name: String,
    pub kind: StrategyKind,
    /// Annualised yield on the capital the strategy ties up, when it is a carry.
    pub apy_pct: Option<f64>,
    /// Immediate edge in bps, when it is a price-gap strategy.
    pub edge_bps: Option<f64>,
    /// Size (USD) the stated yield or edge holds for, when known.
    pub capacity_usd: Option<f64>,
    pub status: String,
    /// Every input the numbers were computed from.
    pub inputs: Value,
    pub risks: Vec<String>,
    pub updated_at_unix_ms: u64,
}

#[derive(Default)]
pub struct StrategyBoard {
    snapshots: Mutex<BTreeMap<String, StrategySnapshot>>,
}

impl StrategyBoard {
    pub fn set(&self, snapshot: StrategySnapshot) {
        self.snapshots
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(snapshot.id.clone(), snapshot);
    }

    pub fn all(&self) -> Vec<StrategySnapshot> {
        self.snapshots
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .values()
            .cloned()
            .collect()
    }

    /// Withdraw estimates whose source data is being refreshed.
    pub fn clear_prefix(&self, prefix: &str) {
        self.snapshots
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .retain(|id, _| !id.starts_with(prefix));
    }
}

/// Delta-neutral carry: hold `1` unit of the staked asset and short `1` unit of
/// the perp. Income = staking + short funding on the spot notional; capital =
/// spot + perp margin (`1 / leverage` of the notional). Round-trip entry/exit
/// costs are amortised over the holding period.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DeltaNeutral {
    pub staking_apy: f64,
    /// Annualised funding the short receives (negative when shorts pay).
    pub short_funding_apy: f64,
    pub perp_leverage: f64,
    /// Entry + exit costs as a fraction of notional (fees, spreads).
    pub round_trip_cost: f64,
    pub holding_days: f64,
}

impl DeltaNeutral {
    pub fn net_apy(&self) -> f64 {
        let capital_per_notional = 1.0 + 1.0 / self.perp_leverage.max(0.01);
        let gross = (self.staking_apy + self.short_funding_apy) / capital_per_notional;
        let amortised_cost =
            self.round_trip_cost / capital_per_notional * 365.0 / self.holding_days.max(1.0);
        gross - amortised_cost
    }
}

/// Converts a per-period funding rate to an annualised rate for the short side.
pub fn annualise_funding(rate_per_period: f64, period_hours: f64) -> f64 {
    rate_per_period * (24.0 * 365.0) / period_hours.max(1e-9)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refreshing_strategy_family_removes_missing_markets_and_preserves_other_strategies() {
        let board = StrategyBoard::default();
        for id in [
            "loop:jito:kamino:old",
            "loop:jito:juplend:old",
            "carry:jito",
        ] {
            board.set(StrategySnapshot {
                id: id.to_owned(),
                name: id.to_owned(),
                kind: StrategyKind::Carry,
                apy_pct: Some(8.0),
                edge_bps: None,
                capacity_usd: Some(100.0),
                status: "ready".to_owned(),
                inputs: serde_json::json!({}),
                risks: Vec::new(),
                updated_at_unix_ms: 1,
            });
        }
        board.clear_prefix("loop:");
        assert_eq!(
            board
                .all()
                .iter()
                .map(|row| row.id.as_str())
                .collect::<Vec<_>>(),
            ["carry:jito"],
            "an empty or partial lending refresh must withdraw every previous loop estimate"
        );
    }

    #[test]
    fn delta_neutral_at_1x_splits_income_over_spot_plus_margin() {
        // The talk's example: 7.2% staking + 9.4% funding, short at 1x → ≈ 8.3% on deposits.
        let carry = DeltaNeutral {
            staking_apy: 0.072,
            short_funding_apy: 0.094,
            perp_leverage: 1.0,
            round_trip_cost: 0.0,
            holding_days: 30.0,
        };
        assert!((carry.net_apy() - 0.083).abs() < 1e-9);
        // 3x leverage needs a third of the margin: capital 1.333 per notional.
        let levered = DeltaNeutral {
            perp_leverage: 3.0,
            ..carry
        };
        assert!((levered.net_apy() - 0.166 / (4.0 / 3.0)).abs() < 1e-9);
    }

    #[test]
    fn negative_funding_and_round_trip_costs_reduce_the_yield() {
        let carry = DeltaNeutral {
            staking_apy: 0.07,
            short_funding_apy: -0.03,
            perp_leverage: 1.0,
            round_trip_cost: 0.002,
            holding_days: 30.0,
        };
        // (0.04 / 2) − (0.002 / 2) × 365/30
        assert!((carry.net_apy() - (0.02 - 0.001 * 365.0 / 30.0)).abs() < 1e-12);
    }

    #[test]
    fn funding_annualises_by_its_period() {
        assert!(
            (annualise_funding(0.0000125, 1.0) - 0.1095).abs() < 1e-12,
            "1.25 bp/h ≈ 10.95%/yr"
        );
        assert!(
            (annualise_funding(0.0001, 8.0) - 0.1095).abs() < 1e-12,
            "1 bp per 8h ≈ 10.95%/yr"
        );
    }
}
