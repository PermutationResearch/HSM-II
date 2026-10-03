//! Venue-neutral atomic two-pool arbitrage on one chain.
//!
//! Every venue adapter answers one question — "for `amount_in` of this mint,
//! how much of the other mint comes out, after every fee the program charges?"
//! A route spends `x` of the quote mint on pool `buy`, receives base, and sells
//! all of that base on pool `sell`. Both swaps go in one transaction, so the
//! route is atomic; the size `x` is chosen by `sizing::best_size`.

use crate::sizing::best_size;

/// Exact-input quoting for one pool, from an in-memory snapshot of its state.
pub trait PoolQuoter: Send + Sync {
    /// Venue label, e.g. `meteora_dlmm`, `raydium_cpmm`.
    fn venue(&self) -> &'static str;
    fn pool_address(&self) -> String;
    /// Output amount (raw units, after all fees) for `amount_in` raw units in.
    /// `base_to_quote = true` sells base for quote. `None` when the pool cannot
    /// fill the amount (not enough liquidity, disabled, or an unknown fee input).
    fn quote_exact_in(&self, base_to_quote: bool, amount_in: u64) -> Option<u64>;
    /// Chain slot or block the snapshot was read at.
    fn observed_slot(&self) -> u64;
    /// The venue's exact-input swap instruction for `trader`, built from the same
    /// snapshot that priced it (vaults, tick or bin arrays, fee accounts).
    fn swap_instruction(
        &self,
        trader: &crate::sol_exec::Trader,
        base_to_quote: bool,
        amount_in: u64,
        min_out: u64,
    ) -> anyhow::Result<solana_sdk::instruction::Instruction>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AtomicRoute {
    pub buy_index: usize,
    pub sell_index: usize,
    /// Quote spent on the buy pool.
    pub quote_in: u64,
    /// Base received from the buy pool and sold on the sell pool.
    pub base_amount: u64,
    /// Quote received from the sell pool.
    pub quote_out: u64,
    /// `quote_out - quote_in`, before transaction costs.
    pub gross_edge: i128,
}

/// Round-trip edge for spending `quote_in` on `buy` and selling everything on `sell`.
pub fn round_trip(
    buy: &dyn PoolQuoter,
    sell: &dyn PoolQuoter,
    quote_in: u64,
) -> Option<(u64, u64)> {
    let base_amount = buy.quote_exact_in(false, quote_in)?;
    if base_amount == 0 {
        return None;
    }
    let quote_out = sell.quote_exact_in(true, base_amount)?;
    Some((base_amount, quote_out))
}

/// Best size for every ordered pool pair; returns routes whose gross edge exceeds
/// `min_gross_edge` (in quote raw units), best first.
pub fn find_routes(
    pools: &[Box<dyn PoolQuoter>],
    min_quote_in: u64,
    max_quote_in: u64,
    grid_points: usize,
    min_gross_edge: i128,
) -> Vec<AtomicRoute> {
    let mut routes = Vec::new();
    for (buy_index, buy) in pools.iter().enumerate() {
        for (sell_index, sell) in pools.iter().enumerate() {
            if buy_index == sell_index {
                continue;
            }
            let edge = |quote_in: u64| {
                round_trip(buy.as_ref(), sell.as_ref(), quote_in)
                    .map(|(_, quote_out)| i128::from(quote_out) - i128::from(quote_in))
            };
            let Some((quote_in, gross_edge)) =
                best_size(min_quote_in, max_quote_in, grid_points, edge)
            else {
                continue;
            };
            if gross_edge <= min_gross_edge {
                continue;
            }
            // Re-quote at the chosen size so the route records the exact legs.
            let Some((base_amount, quote_out)) = round_trip(buy.as_ref(), sell.as_ref(), quote_in)
            else {
                continue;
            };
            routes.push(AtomicRoute {
                buy_index,
                sell_index,
                quote_in,
                base_amount,
                quote_out,
                gross_edge,
            });
        }
    }
    routes.sort_by(|a, b| b.gross_edge.cmp(&a.gross_edge));
    routes
}

/// Per-attempt costs in quote raw units. The on-chain profit guard must be set
/// to cover these, never to zero: a route that only beats zero before fees is a
/// loss once the transaction is paid for.
#[derive(Debug, Clone, Copy)]
pub struct SubmitPolicy {
    /// Base signature fee plus priority fee for one transaction.
    pub tx_fee: u64,
    /// Share of the gross edge offered as the bundle tip, in basis points.
    pub tip_share_bps: u64,
    /// Minimum tip the relay accepts.
    pub min_tip: u64,
    /// Extra margin for quote drift between observation and landing.
    pub safety_margin: u64,
    /// Snapshots older than this many slots are never acted on.
    pub max_state_age_slots: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// Submit with this tip and this on-chain `min_profit` (quote raw units).
    Submit {
        tip: u64,
        min_profit: u64,
        expected_net: u64,
    },
    Skip(SkipReason),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkipReason {
    StaleState,
    EdgeBelowCosts,
}

impl SubmitPolicy {
    /// Tip offered for a route before testing whether costs and margin clear.
    pub fn tip_for_gross(&self, gross: u64) -> u64 {
        let share = u64::try_from(u128::from(gross) * u128::from(self.tip_share_bps) / 10_000)
            .unwrap_or(u64::MAX);
        share.max(self.min_tip)
    }

    /// Decides whether a route is worth one bundle. `state_age_slots` is the age
    /// of the oldest pool snapshot the route was priced from.
    pub fn decide(&self, route: &AtomicRoute, state_age_slots: u64) -> Decision {
        if state_age_slots > self.max_state_age_slots {
            return Decision::Skip(SkipReason::StaleState);
        }
        let Ok(gross) = u64::try_from(route.gross_edge) else {
            return Decision::Skip(SkipReason::EdgeBelowCosts);
        };
        let tip = self.tip_for_gross(gross);
        let costs = self
            .tx_fee
            .saturating_add(tip)
            .saturating_add(self.safety_margin);
        if gross <= costs {
            return Decision::Skip(SkipReason::EdgeBelowCosts);
        }
        // The program pays the tip and fee out of the swap proceeds, so its
        // balance must grow by at least fee + tip; the margin absorbs drift.
        Decision::Submit {
            tip,
            min_profit: self.tx_fee.saturating_add(tip),
            expected_net: gross - self.tx_fee - tip,
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Constant-product pool with a fee on input, integer math like CPMM-style AMMs.
    pub struct TestCpPool {
        pub base_reserve: u64,
        pub quote_reserve: u64,
        pub fee_ppm: u64,
    }

    impl PoolQuoter for TestCpPool {
        fn venue(&self) -> &'static str {
            "test_cp"
        }
        fn pool_address(&self) -> String {
            format!("{}/{}", self.base_reserve, self.quote_reserve)
        }
        fn quote_exact_in(&self, base_to_quote: bool, amount_in: u64) -> Option<u64> {
            let (reserve_in, reserve_out) = if base_to_quote {
                (self.base_reserve, self.quote_reserve)
            } else {
                (self.quote_reserve, self.base_reserve)
            };
            let fee = (u128::from(amount_in) * u128::from(self.fee_ppm)).div_ceil(1_000_000);
            let net_in = u128::from(amount_in) - fee;
            let out = net_in * u128::from(reserve_out) / (u128::from(reserve_in) + net_in);
            u64::try_from(out).ok()
        }
        fn observed_slot(&self) -> u64 {
            1
        }
        fn swap_instruction(
            &self,
            _: &crate::sol_exec::Trader,
            _: bool,
            _: u64,
            _: u64,
        ) -> anyhow::Result<solana_sdk::instruction::Instruction> {
            anyhow::bail!("the test pool has no on-chain program")
        }
    }

    fn pool(base: u64, quote: u64, fee_ppm: u64) -> Box<dyn PoolQuoter> {
        Box::new(TestCpPool {
            base_reserve: base,
            quote_reserve: quote,
            fee_ppm,
        })
    }

    #[test]
    fn finds_the_cheap_to_expensive_route_and_its_optimal_size() {
        // Base costs 100 on pool 0 and 102 on pool 1, both 0.25% fee, deep pools.
        let pools = vec![
            pool(1_000_000, 100_000_000, 2_500),
            pool(1_000_000, 102_000_000, 2_500),
        ];
        let routes = find_routes(&pools, 1_000, 50_000_000, 24, 0);
        assert_eq!(routes.len(), 1, "only cheap→expensive is profitable");
        let route = &routes[0];
        assert_eq!((route.buy_index, route.sell_index), (0, 1));
        assert!(route.gross_edge > 0);
        // The edge must be a local maximum: a bit smaller or larger earns less.
        let at = |x: u64| {
            round_trip(pools[0].as_ref(), pools[1].as_ref(), x)
                .map(|(_, out)| i128::from(out) - i128::from(x))
        };
        let best = at(route.quote_in).unwrap();
        assert_eq!(best, route.gross_edge);
        assert!(at(route.quote_in * 9 / 10).unwrap() <= best);
        assert!(at(route.quote_in * 11 / 10).unwrap() <= best);
    }

    #[test]
    fn fees_larger_than_the_gap_leave_no_route() {
        // 0.5% price gap, 0.3% fee per leg → round trip loses.
        let pools = vec![
            pool(1_000_000, 100_000_000, 3_000),
            pool(1_000_000, 100_500_000, 3_000),
        ];
        assert!(find_routes(&pools, 1_000, 50_000_000, 24, 0).is_empty());
    }

    fn route_with_edge(gross_edge: i128) -> AtomicRoute {
        AtomicRoute {
            buy_index: 0,
            sell_index: 1,
            quote_in: 1_000_000,
            base_amount: 10,
            quote_out: 1_000_000,
            gross_edge,
        }
    }

    const POLICY: SubmitPolicy = SubmitPolicy {
        tx_fee: 5_300,
        tip_share_bps: 5_000,
        min_tip: 1_000,
        safety_margin: 500,
        max_state_age_slots: 1,
    };

    #[test]
    fn the_sampled_loss_pattern_is_skipped() {
        // SolanaMevBot sample: ~5.3k lamports of fees against 5–500 lamports of profit.
        for gross in [5, 276, 500] {
            assert_eq!(
                POLICY.decide(&route_with_edge(gross), 0),
                Decision::Skip(SkipReason::EdgeBelowCosts),
                "gross {gross} cannot pay a 5.3k fee"
            );
        }
    }

    #[test]
    fn profitable_routes_carry_a_guard_that_covers_fee_and_tip() {
        let Decision::Submit {
            tip,
            min_profit,
            expected_net,
        } = POLICY.decide(&route_with_edge(40_000), 0)
        else {
            panic!("40k gross clears 5.3k fee + 20k tip + 0.5k margin");
        };
        assert_eq!(tip, 20_000, "50% tip share");
        assert_eq!(POLICY.tip_for_gross(40_000), tip);
        assert_eq!(min_profit, 25_300, "guard = fee + tip, never zero");
        assert_eq!(expected_net, 14_700);
    }

    #[test]
    fn stale_snapshots_are_never_acted_on() {
        assert_eq!(
            POLICY.decide(&route_with_edge(1_000_000), 2),
            Decision::Skip(SkipReason::StaleState)
        );
    }

    #[test]
    fn min_gross_edge_filters_small_routes() {
        let pools = vec![
            pool(1_000_000, 100_000_000, 2_500),
            pool(1_000_000, 102_000_000, 2_500),
        ];
        let best = find_routes(&pools, 1_000, 50_000_000, 24, 0)[0].gross_edge;
        assert!(find_routes(&pools, 1_000, 50_000_000, 24, best).is_empty());
    }
}
