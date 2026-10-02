//! LST venue finder: every way into or out of a liquid staking token at a
//! client's size, priced all-in against the stake pool's redemption value.
//!
//! This answers the question a staking desk (a Figment-style provider) gets from
//! clients: "I want X SOL of JitoSOL exposure: where do I get it cheapest, and
//! where do I get out?" Routes:
//!
//! - enter: stake-pool SOL deposit (mints at the pool rate minus the deposit fee)
//!   or a DEX buy on each quoted pool;
//! - exit: a DEX sell on each quoted pool, or unstake through the stake pool
//!   (redeems at the rate minus the withdrawal fee, but waits for the epoch).
//!
//! Costs are in bps of fair value at the pool's exchange rate, so a route can be
//! negative (cheaper than fair) when the DEX trades at a discount on entry or a
//! premium on exit. All quotes come from the lane's exact venue math.
//!
//! Capacity: the carry APY on the board subtracts an assumed round-trip cost
//! (`round_trip_cost_bps`). `capacity_sol` is the largest tested size whose
//! *measured* best instant round trip stays within that assumption, i.e. the size
//! up to which the stated APY holds. In the Robinhood Chain launch study, edges
//! that looked real at $100 vanished at $1,000 from price impact alone, so
//! capacity is reported from quotes, never assumed.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    Enter,
    Exit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RouteKind {
    /// Stake-pool SOL deposit: mint at the pool rate.
    Deposit,
    /// Swap on a DEX pool.
    Dex,
    /// Stake-pool withdrawal: redeem at the rate after stake deactivation.
    Unstake,
}

/// One executable way in or out at one size, as quoted.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VenueRoute {
    pub venue: String,
    pub kind: RouteKind,
    pub side: Side,
    /// SOL value of the position: SOL spent on entry, fair SOL value held on exit.
    pub size_sol: f64,
    /// What the route delivers: LST units on entry, SOL on exit.
    pub received: f64,
    /// Seconds before the proceeds are usable (unstake waits for the epoch).
    pub wait_secs: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RankedRoute {
    #[serde(flatten)]
    pub route: VenueRoute,
    /// What the route would deliver at the pool's exchange rate with no fees.
    pub fair: f64,
    /// Shortfall vs fair, in bps (negative = better than fair).
    pub cost_bps: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VenueBook {
    pub asset: String,
    pub size_sol: f64,
    pub sol_per_lst: f64,
    pub enter: Vec<RankedRoute>,
    pub exit: Vec<RankedRoute>,
    /// Cheapest entry + cheapest exit that pays out now (no unstake wait).
    pub best_instant_round_trip_bps: Option<f64>,
    /// Cheapest entry + cheapest exit of any kind.
    pub best_round_trip_bps: Option<f64>,
}

/// What `route` would deliver at the exchange rate with no fees or slippage.
pub fn fair_received(side: Side, size_sol: f64, sol_per_lst: f64) -> f64 {
    match side {
        Side::Enter => size_sol / sol_per_lst,
        Side::Exit => size_sol,
    }
}

pub fn rank(routes: Vec<VenueRoute>, sol_per_lst: f64, side: Side) -> Vec<RankedRoute> {
    let mut ranked: Vec<RankedRoute> = routes
        .into_iter()
        .filter(|r| r.side == side && r.received.is_finite() && r.received > 0.0)
        .map(|route| {
            let fair = fair_received(side, route.size_sol, sol_per_lst);
            let cost_bps = (fair - route.received) / fair * 10_000.0;
            RankedRoute {
                route,
                fair,
                cost_bps,
            }
        })
        .collect();
    ranked.sort_by(|a, b| {
        a.cost_bps
            .total_cmp(&b.cost_bps)
            .then(a.route.wait_secs.total_cmp(&b.route.wait_secs))
    });
    ranked
}

pub fn book(asset: &str, size_sol: f64, sol_per_lst: f64, routes: Vec<VenueRoute>) -> VenueBook {
    let enter = rank(routes.clone(), sol_per_lst, Side::Enter);
    let exit = rank(routes, sol_per_lst, Side::Exit);
    let best_enter = enter.first().map(|r| r.cost_bps);
    let best_exit_any = exit.first().map(|r| r.cost_bps);
    let best_exit_now = exit
        .iter()
        .find(|r| r.route.wait_secs == 0.0)
        .map(|r| r.cost_bps);
    VenueBook {
        asset: asset.to_owned(),
        size_sol,
        sol_per_lst,
        best_instant_round_trip_bps: best_enter.zip(best_exit_now).map(|(a, b)| a + b),
        best_round_trip_bps: best_enter.zip(best_exit_any).map(|(a, b)| a + b),
        enter,
        exit,
    }
}

/// Largest tested size whose instant round trip is within `budget_bps`, scanning
/// sizes in increasing order and stopping at the first failure (so a size is only
/// reported if every smaller tested size also fits). `None` if the smallest fails.
pub fn capacity_sol(books: &[VenueBook], budget_bps: f64) -> Option<f64> {
    let mut sorted: Vec<&VenueBook> = books.iter().collect();
    sorted.sort_by(|a, b| a.size_sol.total_cmp(&b.size_sol));
    let mut capacity = None;
    for b in sorted {
        match b.best_instant_round_trip_bps {
            Some(cost) if cost <= budget_bps => capacity = Some(b.size_sol),
            _ => break,
        }
    }
    capacity
}

/// The book whose size is the smallest tested size at or above `size_sol`,
/// or the largest tested size if the request exceeds all of them.
pub fn book_for_size(books: &[VenueBook], size_sol: f64) -> Option<&VenueBook> {
    let at_or_above = books
        .iter()
        .filter(|b| b.size_sol >= size_sol)
        .min_by(|a, b| a.size_sol.total_cmp(&b.size_sol));
    at_or_above.or_else(|| {
        books
            .iter()
            .max_by(|a, b| a.size_sol.total_cmp(&b.size_sol))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f64 = 1.25; // SOL per LST

    fn route(
        venue: &str,
        kind: RouteKind,
        side: Side,
        size_sol: f64,
        received: f64,
        wait_secs: f64,
    ) -> VenueRoute {
        VenueRoute {
            venue: venue.to_owned(),
            kind,
            side,
            size_sol,
            received,
            wait_secs,
        }
    }

    /// 100 SOL: deposit mints at 10 bps fee, the DEX buys at 30 bps worse than fair;
    /// the DEX sells 20 bps under fair; unstake is 5 bps but waits two days.
    fn routes_at(size: f64, dex_slip_bps: f64) -> Vec<VenueRoute> {
        let fair_lst = size / RATE;
        vec![
            route(
                "stake_pool",
                RouteKind::Deposit,
                Side::Enter,
                size,
                fair_lst * (1.0 - 0.0010),
                0.0,
            ),
            route(
                "orca:JitoSOL/SOL",
                RouteKind::Dex,
                Side::Enter,
                size,
                fair_lst * (1.0 - dex_slip_bps / 1e4),
                0.0,
            ),
            route(
                "orca:JitoSOL/SOL",
                RouteKind::Dex,
                Side::Exit,
                size,
                size * (1.0 - (dex_slip_bps - 10.0) / 1e4),
                0.0,
            ),
            route(
                "stake_pool",
                RouteKind::Unstake,
                Side::Exit,
                size,
                size * (1.0 - 0.0005),
                172_800.0,
            ),
        ]
    }

    #[test]
    fn routes_rank_cheapest_first_with_costs_against_fair_value() {
        let b = book("JitoSOL", 100.0, RATE, routes_at(100.0, 30.0));
        assert_eq!(
            b.enter[0].route.kind,
            RouteKind::Deposit,
            "deposit (10 bps) beats the DEX (30 bps): {:?}",
            b.enter
        );
        assert!((b.enter[0].cost_bps - 10.0).abs() < 1e-9);
        assert!(
            (b.enter[0].fair - 80.0).abs() < 1e-12,
            "fair LST for 100 SOL at 1.25 SOL/LST is 80"
        );
        assert_eq!(
            b.exit[0].route.kind,
            RouteKind::Unstake,
            "unstake (5 bps) is cheapest on cost alone"
        );
        assert!((b.best_round_trip_bps.unwrap() - 15.0).abs() < 1e-9);
    }

    #[test]
    fn instant_round_trip_skips_routes_that_wait() {
        let b = book("JitoSOL", 100.0, RATE, routes_at(100.0, 30.0));
        // deposit 10 bps + DEX sell 20 bps; the 5 bps unstake waits two days.
        assert!(
            (b.best_instant_round_trip_bps.unwrap() - 30.0).abs() < 1e-9,
            "{b:?}"
        );
    }

    #[test]
    fn a_dex_premium_shows_as_negative_cost() {
        let routes = vec![route("pool", RouteKind::Dex, Side::Exit, 100.0, 100.4, 0.0)];
        let ranked = rank(routes, RATE, Side::Exit);
        assert!(
            (ranked[0].cost_bps + 40.0).abs() < 1e-9,
            "selling 40 bps above fair is -40 bps cost: {ranked:?}"
        );
    }

    #[test]
    fn unquotable_routes_are_dropped() {
        let routes = vec![
            route("dry", RouteKind::Dex, Side::Enter, 100.0, 0.0, 0.0),
            route("nan", RouteKind::Dex, Side::Enter, 100.0, f64::NAN, 0.0),
        ];
        assert!(rank(routes, RATE, Side::Enter).is_empty());
    }

    #[test]
    fn capacity_is_the_largest_size_whose_measured_round_trip_fits_the_assumption() {
        // Slippage grows with size: 10, 20, 40, 80 bps DEX exits (entry via 10 bps deposit).
        let books: Vec<VenueBook> = [
            (10.0, 20.0),
            (100.0, 30.0),
            (1_000.0, 50.0),
            (10_000.0, 90.0),
        ]
        .iter()
        .map(|(size, slip)| book("JitoSOL", *size, RATE, routes_at(*size, *slip)))
        .collect();
        // round trips: 10+10, 10+20, 10+40, 10+80 = 20, 30, 50, 90 bps
        assert_eq!(capacity_sol(&books, 50.0), Some(1_000.0));
        assert_eq!(capacity_sol(&books, 25.0), Some(10.0));
        assert_eq!(
            capacity_sol(&books, 15.0),
            None,
            "even the smallest size exceeds a 15 bps budget"
        );
    }

    #[test]
    fn capacity_stops_at_the_first_size_that_fails() {
        let mut books: Vec<VenueBook> = [(10.0, 20.0), (100.0, 90.0), (1_000.0, 30.0)]
            .iter()
            .map(|(size, slip)| book("JitoSOL", *size, RATE, routes_at(*size, *slip)))
            .collect();
        books.reverse(); // order of input must not matter
        assert_eq!(
            capacity_sol(&books, 50.0),
            Some(10.0),
            "a failing middle size caps capacity"
        );
    }

    #[test]
    fn book_for_size_picks_the_next_tested_size_up() {
        let books: Vec<VenueBook> = [10.0, 100.0, 1_000.0]
            .iter()
            .map(|size| book("JitoSOL", *size, RATE, routes_at(*size, 30.0)))
            .collect();
        assert_eq!(book_for_size(&books, 50.0).unwrap().size_sol, 100.0);
        assert_eq!(book_for_size(&books, 100.0).unwrap().size_sol, 100.0);
        assert_eq!(
            book_for_size(&books, 5_000.0).unwrap().size_sol,
            1_000.0,
            "above the grid returns the largest"
        );
        assert!(book_for_size(&[], 1.0).is_none());
    }
}
