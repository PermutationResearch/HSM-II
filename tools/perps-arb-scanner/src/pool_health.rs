//! Pool health: watch a Uniswap v4 pool's liquidity for withdrawals.
//!
//! In the Robinhood Chain launch study (docs/research/2026-09-30-robinhood-chain-
//! launch-risk-and-sniping.md), most rugs were a liquidity pull, visible in
//! PoolManager `ModifyLiquidity` logs before the price moved. The same signal is
//! a venue risk for any pool a strategy routes through: a client sizing into a
//! pool whose liquidity is leaving gets a worse exit than the quote says.
//!
//! The tracker is fed decoded pool events:
//! - `on_swap`: the post-swap in-range liquidity. This sets the baseline.
//! - `on_modify`: a `liquidityDelta` (positive = add, negative = remove).
//!
//! `assess` reports the share of the window-start liquidity withdrawn in the last
//! `window_blocks`. Deltas are applied to the in-range liquidity, which is exact
//! only for positions whose range spans the current tick, so a report is an
//! estimate. Thresholds are defaults from the launch study (a 50% pull was the
//! sniper's bail signal), not calibrated for stock-token pools.

use serde::Serialize;
use std::collections::VecDeque;

/// About one hour of Robinhood Chain blocks (~0.1 s each).
pub const DEFAULT_WINDOW_BLOCKS: u64 = 36_000;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HealthPolicy {
    pub window_blocks: u64,
    /// Withdrawn share of window-start liquidity that raises `Watch`.
    pub watch_frac: f64,
    /// Withdrawn share that raises `Pulled`.
    pub pulled_frac: f64,
}

impl Default for HealthPolicy {
    fn default() -> Self {
        Self {
            window_blocks: DEFAULT_WINDOW_BLOCKS,
            watch_frac: 0.25,
            pulled_frac: 0.5,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HealthLevel {
    /// No baseline yet: no swap seen since tracking started or since a reorg.
    Unknown,
    Ok,
    Watch,
    Pulled,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HealthReport {
    pub level: HealthLevel,
    /// Withdrawn share of the liquidity the pool had at the start of the window.
    pub withdrawn_frac: Option<f64>,
    pub withdrawn_liquidity: u128,
    pub added_liquidity: u128,
    pub active_liquidity: Option<u128>,
    pub window_blocks: u64,
    pub last_event_block: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct PoolHealth {
    policy: HealthPolicy,
    active: Option<u128>,
    removals: VecDeque<(u64, u128)>,
    adds: VecDeque<(u64, u128)>,
    last_block: Option<u64>,
}

impl PoolHealth {
    pub fn new(policy: HealthPolicy) -> Self {
        Self {
            policy,
            active: None,
            removals: VecDeque::new(),
            adds: VecDeque::new(),
            last_block: None,
        }
    }

    /// A swap reports the pool's in-range liquidity after it executed.
    pub fn on_swap(&mut self, block: u64, liquidity_after: u128) {
        self.active = Some(liquidity_after);
        self.touch(block);
    }

    /// A `ModifyLiquidity` log: positive adds, negative removes.
    pub fn on_modify(&mut self, block: u64, liquidity_delta: i128) {
        let amount = liquidity_delta.unsigned_abs();
        if liquidity_delta >= 0 {
            self.adds.push_back((block, amount));
            self.active = self.active.map(|l| l.saturating_add(amount));
        } else {
            self.removals.push_back((block, amount));
            self.active = self.active.map(|l| l.saturating_sub(amount));
        }
        self.touch(block);
    }

    /// Forget everything after a reorg: a removed log cannot be undone exactly.
    pub fn reset(&mut self) {
        self.active = None;
        self.removals.clear();
        self.adds.clear();
        self.last_block = None;
    }

    pub fn assess(&mut self, now_block: u64) -> HealthReport {
        let floor = now_block.saturating_sub(self.policy.window_blocks);
        prune(&mut self.removals, floor);
        prune(&mut self.adds, floor);
        let withdrawn: u128 = self.removals.iter().map(|(_, a)| a).sum();
        let added: u128 = self.adds.iter().map(|(_, a)| a).sum();
        let withdrawn_frac = self
            .active
            .map(|now| withdrawn_share(now, withdrawn, added));
        HealthReport {
            level: level_for(withdrawn_frac, &self.policy),
            withdrawn_frac,
            withdrawn_liquidity: withdrawn,
            added_liquidity: added,
            active_liquidity: self.active,
            window_blocks: self.policy.window_blocks,
            last_event_block: self.last_block,
        }
    }

    fn touch(&mut self, block: u64) {
        self.last_block = Some(self.last_block.map_or(block, |b| b.max(block)));
    }
}

fn prune(events: &mut VecDeque<(u64, u128)>, floor: u64) {
    while events.front().is_some_and(|(b, _)| *b < floor) {
        events.pop_front();
    }
}

/// Withdrawn share of window-start liquidity, reconstructed as now + withdrawn - added.
fn withdrawn_share(active_now: u128, withdrawn: u128, added: u128) -> f64 {
    let start = active_now.saturating_add(withdrawn).saturating_sub(added);
    if start == 0 {
        return if withdrawn > 0 { 1.0 } else { 0.0 };
    }
    (withdrawn as f64 / start as f64).min(1.0)
}

fn level_for(withdrawn_frac: Option<f64>, policy: &HealthPolicy) -> HealthLevel {
    match withdrawn_frac {
        None => HealthLevel::Unknown,
        Some(f) if f >= policy.pulled_frac => HealthLevel::Pulled,
        Some(f) if f >= policy.watch_frac => HealthLevel::Watch,
        Some(_) => HealthLevel::Ok,
    }
}

/// One line for a strategy's `risks`, or `None` while the pool looks healthy.
pub fn risk_line(pool_label: &str, report: &HealthReport) -> Option<String> {
    let pct = report.withdrawn_frac.unwrap_or(0.0) * 100.0;
    let minutes = report.window_blocks as f64 / 600.0;
    match report.level {
        HealthLevel::Pulled => Some(format!(
            "{pool_label}: {pct:.0}% of its liquidity was withdrawn in the last {minutes:.0} min; exit depth may be gone"
        )),
        HealthLevel::Watch => Some(format!(
            "{pool_label}: {pct:.0}% of its liquidity was withdrawn in the last {minutes:.0} min; quoted capacity may not hold"
        )),
        HealthLevel::Ok | HealthLevel::Unknown => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tracker() -> PoolHealth {
        PoolHealth::new(HealthPolicy {
            window_blocks: 1_000,
            ..HealthPolicy::default()
        })
    }

    #[test]
    fn unknown_until_a_swap_sets_the_baseline() {
        let mut h = tracker();
        h.on_modify(10, -500);
        let r = h.assess(20);
        assert_eq!(
            r.level,
            HealthLevel::Unknown,
            "removals before any swap have no baseline: {r:?}"
        );
        assert_eq!(r.withdrawn_frac, None);
    }

    #[test]
    fn steady_pool_is_ok() {
        let mut h = tracker();
        h.on_swap(10, 1_000_000);
        h.on_swap(20, 1_000_000);
        let r = h.assess(30);
        assert_eq!(r.level, HealthLevel::Ok);
        assert_eq!(r.withdrawn_frac, Some(0.0));
    }

    #[test]
    fn partial_withdrawal_raises_watch() {
        let mut h = tracker();
        h.on_swap(10, 1_000_000);
        h.on_modify(20, -300_000);
        let r = h.assess(30);
        assert_eq!(
            r.level,
            HealthLevel::Watch,
            "30% withdrawn should be Watch: {r:?}"
        );
        assert!((r.withdrawn_frac.unwrap() - 0.3).abs() < 1e-12);
    }

    #[test]
    fn majority_withdrawal_raises_pulled_and_a_risk_line() {
        let mut h = tracker();
        h.on_swap(10, 1_000_000);
        h.on_modify(20, -800_000);
        let r = h.assess(30);
        assert_eq!(r.level, HealthLevel::Pulled);
        let line = risk_line("AAPL/USDG v4", &r).expect("pulled pools must produce a risk line");
        assert!(
            line.contains("80%") && line.contains("AAPL/USDG v4"),
            "{line}"
        );
    }

    #[test]
    fn share_is_measured_against_window_start_not_against_later_adds() {
        // 1,000,000 at start; 500,000 added then 750,000 removed in the window:
        // start = 750,000 now + 750,000 removed - 500,000 added = 1,000,000 -> 75%.
        let mut h = tracker();
        h.on_swap(10, 1_000_000);
        h.on_modify(20, 500_000);
        h.on_modify(30, -750_000);
        let r = h.assess(40);
        assert_eq!(r.active_liquidity, Some(750_000));
        assert!((r.withdrawn_frac.unwrap() - 0.75).abs() < 1e-12, "{r:?}");
        assert_eq!(r.level, HealthLevel::Pulled);
    }

    #[test]
    fn withdrawals_age_out_of_the_window() {
        let mut h = tracker();
        h.on_swap(10, 1_000_000);
        h.on_modify(20, -600_000);
        assert_eq!(h.assess(500).level, HealthLevel::Pulled);
        let later = h.assess(2_000);
        assert_eq!(
            later.level,
            HealthLevel::Ok,
            "a pull older than the window must not keep the pool flagged: {later:?}"
        );
        assert_eq!(later.withdrawn_liquidity, 0);
    }

    #[test]
    fn emptied_pool_reports_full_withdrawal() {
        let mut h = tracker();
        h.on_swap(10, 400);
        h.on_modify(20, -400);
        let r = h.assess(30);
        assert_eq!(r.withdrawn_frac, Some(1.0));
        assert_eq!(r.level, HealthLevel::Pulled);
    }

    #[test]
    fn reset_after_reorg_drops_back_to_unknown() {
        let mut h = tracker();
        h.on_swap(10, 1_000_000);
        h.on_modify(20, -900_000);
        h.reset();
        assert_eq!(h.assess(30).level, HealthLevel::Unknown);
    }
}
