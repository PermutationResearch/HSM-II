//! LST loops: deposit an LST as collateral, borrow SOL against it, turn the SOL
//! into more LST, repeat. Everything is denominated in SOL, so SOL's own price
//! does not matter; what matters is the LST/SOL price the lender's oracle uses
//! (a depeg is what liquidates a loop) and the spread between the LST's staking
//! yield and the SOL borrow rate.
//!
//! Pure math: lending-market inputs come from `lending.rs`, staking yield and
//! entry/exit costs from the LST lane. Rates are fractions per year.

use serde::Serialize;

/// One LST on one lending market.
#[derive(Debug, Clone, PartialEq)]
pub struct LoopInputs {
    /// Staking APY of the LST (exchange-rate growth).
    pub staking_apy: f64,
    /// Lending APY the LST collateral itself earns on the market (often 0).
    pub collateral_supply_apy: f64,
    pub sol_borrow_apy: f64,
    /// Highest loan-to-value the market lets you open at.
    pub max_ltv: f64,
    /// Loan-to-value at which the position is liquidated.
    pub liquidation_ltv: f64,
    /// Fraction of `max_ltv` actually used (a safety margin below the cap).
    pub ltv_fraction: f64,
    /// Cost of turning SOL into LST and back, each as a fraction of notional.
    pub entry_cost: f64,
    pub exit_cost: f64,
    pub holding_days: f64,
    /// SOL the market can still lend.
    pub borrowable_sol: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LoopResult {
    pub ltv: f64,
    /// Position size per unit of equity: collateral = leverage, debt = leverage - 1.
    pub leverage: f64,
    /// Yield on equity before entry/exit costs.
    pub gross_apy: f64,
    /// Entry and exit costs on the whole levered notional, spread over `holding_days`.
    pub cost_drag_apy: f64,
    pub net_apy: f64,
    /// Same LST unlevered (staking + collateral supply), for comparison.
    pub unlevered_apy: f64,
    /// SOL borrow rate below which the loop beats holding the LST unlevered
    /// (before costs). Each loop adds (LST yield - borrow rate), so this is the
    /// LST's own yield.
    pub beats_holding_below_borrow_apy: f64,
    /// SOL borrow rate below which the loop's yield is positive at all (before costs).
    pub positive_below_borrow_apy: f64,
    /// Relative fall of the LST/SOL oracle price that triggers liquidation.
    pub depeg_buffer: f64,
    /// Yearly rise of the LTV when borrowing costs more than the LST earns (0 otherwise).
    pub ltv_drift_per_year: f64,
    /// Equity (SOL) the market's borrowable SOL supports at this leverage.
    pub capacity_sol: Option<f64>,
}

impl LoopInputs {
    /// `None` when the market's parameters do not allow a loop (no LTV, or an
    /// LTV at or above the liquidation threshold).
    pub fn evaluate(&self) -> Option<LoopResult> {
        let ltv = self.max_ltv * self.ltv_fraction.clamp(0.0, 1.0);
        if !(ltv > 0.0 && ltv < 1.0 && ltv < self.liquidation_ltv) {
            return None;
        }
        // Repeating deposit → borrow → buy converges to collateral 1/(1-ltv) per unit equity.
        let leverage = 1.0 / (1.0 - ltv);
        let asset_apy = self.staking_apy + self.collateral_supply_apy;
        let gross_apy = leverage * asset_apy - (leverage - 1.0) * self.sol_borrow_apy;
        let cost_drag_apy =
            leverage * (self.entry_cost + self.exit_cost) * 365.0 / self.holding_days.max(1.0);
        // Debt / collateral = ltv now; liquidation when (debt) / (collateral × (1 - d)) = liquidation_ltv.
        let depeg_buffer = 1.0 - ltv / self.liquidation_ltv;
        Some(LoopResult {
            ltv,
            leverage,
            gross_apy,
            cost_drag_apy,
            net_apy: gross_apy - cost_drag_apy,
            unlevered_apy: asset_apy,
            beats_holding_below_borrow_apy: asset_apy,
            positive_below_borrow_apy: asset_apy * leverage / (leverage - 1.0),
            depeg_buffer,
            ltv_drift_per_year: (self.sol_borrow_apy - asset_apy).max(0.0),
            capacity_sol: self
                .borrowable_sol
                .map(|sol| sol.max(0.0) / (leverage - 1.0)),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inputs() -> LoopInputs {
        LoopInputs {
            staking_apy: 0.07,
            collateral_supply_apy: 0.0,
            sol_borrow_apy: 0.05,
            max_ltv: 0.9,
            liquidation_ltv: 0.95,
            ltv_fraction: 1.0,
            entry_cost: 0.0,
            exit_cost: 0.0,
            holding_days: 365.0,
            borrowable_sol: Some(90_000.0),
        }
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn leverage_and_yield_follow_the_ltv() {
        let result = inputs().evaluate().unwrap();
        // 90% LTV: 10x collateral, 9x debt. 10 × 7% − 9 × 5% = 25%.
        assert!(close(result.leverage, 10.0));
        assert!(close(result.gross_apy, 0.25));
        assert!(close(result.net_apy, 0.25), "no costs configured");
        // Holding the LST alone earns 7%. The loop beats that while SOL costs less than 7%,
        // and still yields something positive up to 7% × 10/9 ≈ 7.78%.
        assert!(close(result.unlevered_apy, 0.07));
        assert!(close(result.beats_holding_below_borrow_apy, 0.07));
        assert!(close(result.positive_below_borrow_apy, 0.07 * 10.0 / 9.0));
        // 90/95: a 5.26% LST/SOL oracle drop liquidates.
        assert!(close(result.depeg_buffer, 1.0 - 0.9 / 0.95));
        assert!(
            close(result.capacity_sol.unwrap(), 10_000.0),
            "90,000 borrowable / 9 debt per unit equity"
        );
        assert_eq!(
            result.ltv_drift_per_year, 0.0,
            "staking out-earns borrowing"
        );
    }

    #[test]
    fn costs_are_paid_on_the_whole_levered_notional() {
        // 10 bps in, 10 bps out on 10x notional, held 30 days: 20 bps × 10 × 365/30.
        let result = LoopInputs {
            entry_cost: 0.001,
            exit_cost: 0.001,
            holding_days: 30.0,
            ..inputs()
        }
        .evaluate()
        .unwrap();
        assert!(close(result.cost_drag_apy, 0.002 * 10.0 * 365.0 / 30.0));
        assert!(
            result.net_apy < 0.01,
            "short holds cannot amortise 10x entry and exit: {result:?}"
        );
    }

    #[test]
    fn a_safety_margin_lowers_leverage_and_widens_the_depeg_buffer() {
        let full = inputs().evaluate().unwrap();
        let safer = LoopInputs {
            ltv_fraction: 0.8,
            ..inputs()
        }
        .evaluate()
        .unwrap();
        assert!(close(safer.ltv, 0.72));
        assert!(safer.leverage < full.leverage && safer.depeg_buffer > full.depeg_buffer);
    }

    #[test]
    fn the_loop_beats_holding_exactly_when_borrowing_costs_less_than_the_lst_earns() {
        for borrow in [0.069, 0.0699] {
            let below = LoopInputs {
                sol_borrow_apy: borrow,
                ..inputs()
            }
            .evaluate()
            .unwrap();
            assert!(below.gross_apy > below.unlevered_apy, "borrow {borrow}");
        }
        let above = LoopInputs {
            sol_borrow_apy: 0.0701,
            ..inputs()
        }
        .evaluate()
        .unwrap();
        assert!(
            above.gross_apy < above.unlevered_apy && above.gross_apy > 0.0,
            "worse than holding, still positive"
        );
    }

    #[test]
    fn expensive_borrowing_loses_money_and_drifts_toward_liquidation() {
        let result = LoopInputs {
            sol_borrow_apy: 0.09,
            ..inputs()
        }
        .evaluate()
        .unwrap();
        assert!(
            result.net_apy < result.unlevered_apy,
            "borrow above break-even: looping loses"
        );
        assert!(result.net_apy < 0.0);
        assert!(close(result.ltv_drift_per_year, 0.02));
    }

    #[test]
    fn impossible_markets_give_no_loop() {
        assert!(LoopInputs {
            max_ltv: 0.0,
            ..inputs()
        }
        .evaluate()
        .is_none());
        assert!(
            LoopInputs {
                max_ltv: 0.96,
                ..inputs()
            }
            .evaluate()
            .is_none(),
            "LTV above liquidation"
        );
        assert!(LoopInputs {
            borrowable_sol: None,
            ..inputs()
        }
        .evaluate()
        .unwrap()
        .capacity_sol
        .is_none());
    }
}
