//! Trade-size search: find the input size that maximizes an edge function.
//!
//! Edge curves from pool quotes and order-book walks are piecewise (bins, ticks,
//! book levels) and can have several local maxima, so a pure ternary search can
//! lock onto the wrong one. The search scans a log-spaced grid first, then
//! refines around the best grid point with a golden-section search.

/// Returns the size in `[lo, hi]` with the largest edge, and that edge.
/// `edge` returns `None` where a size is not executable (e.g. not enough depth).
pub fn best_size(
    lo: u64,
    hi: u64,
    grid_points: usize,
    edge: impl Fn(u64) -> Option<i128>,
) -> Option<(u64, i128)> {
    if lo == 0 || hi < lo {
        return None;
    }
    let grid = log_grid(lo, hi, grid_points.max(2));
    let mut best: Option<(u64, i128)> = None;
    let mut best_index = 0;
    for (index, &size) in grid.iter().enumerate() {
        let Some(value) = edge(size) else { continue };
        if best.is_none_or(|(_, top)| value > top) {
            best = Some((size, value));
            best_index = index;
        }
    }
    let (mut best_size, mut best_value) = best?;
    // Refine between the grid neighbours of the best point.
    let mut left = grid[best_index.saturating_sub(1)];
    let mut right = grid[(best_index + 1).min(grid.len() - 1)];
    let evaluate = |size: u64| edge(size).unwrap_or(i128::MIN);
    let mut probe_left = golden_left(left, right);
    let mut probe_right = golden_right(left, right);
    let mut value_left = evaluate(probe_left);
    let mut value_right = evaluate(probe_right);
    for _ in 0..64 {
        if right - left <= 2 {
            break;
        }
        if value_left >= value_right {
            right = probe_right;
            probe_right = probe_left;
            value_right = value_left;
            probe_left = golden_left(left, right);
            value_left = evaluate(probe_left);
        } else {
            left = probe_left;
            probe_left = probe_right;
            value_left = value_right;
            probe_right = golden_right(left, right);
            value_right = evaluate(probe_right);
        }
    }
    for (size, value) in [(probe_left, value_left), (probe_right, value_right)] {
        if value > best_value {
            best_size = size;
            best_value = value;
        }
    }
    Some((best_size, best_value))
}

fn golden_left(left: u64, right: u64) -> u64 {
    right - ((right - left) as f64 * 0.618_033_988_75) as u64
}

fn golden_right(left: u64, right: u64) -> u64 {
    left + ((right - left) as f64 * 0.618_033_988_75) as u64
}

fn log_grid(lo: u64, hi: u64, points: usize) -> Vec<u64> {
    let (log_lo, log_hi) = ((lo as f64).ln(), (hi as f64).ln());
    let mut grid: Vec<u64> = (0..points)
        .map(|index| {
            let t = index as f64 / (points - 1) as f64;
            ((log_lo + t * (log_hi - log_lo)).exp().round() as u64).clamp(lo, hi)
        })
        .collect();
    grid.dedup();
    grid
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_peak_of_a_concave_edge() {
        // Classic arb curve: linear gain minus convex price impact, peak at 40_000.
        let edge = |x: u64| {
            let x = x as i128;
            Some(80_000 * x - x * x)
        };
        let (size, value) = best_size(1, 1_000_000, 24, edge).unwrap();
        assert!(
            (size as i128 - 40_000).abs() <= 2,
            "peak at 40_000, got {size}"
        );
        assert_eq!(value, 1_600_000_000 - (size as i128 - 40_000).pow(2));
    }

    #[test]
    fn prefers_the_global_peak_over_a_local_one() {
        // A broad local hump at 600_000 attracts a plain golden-section search
        // (its first probes land at ~382k and ~618k); the larger, narrow peak at
        // 1_000 is only visible to the log-spaced grid scan.
        let edge = |x: u64| {
            let x = x as i128;
            let local = 1_000_000 - (x - 600_000).pow(2) / 100_000;
            let global = 5_000_000 - (x - 1_000).pow(2) * 10;
            Some(local.max(global))
        };
        let (size, value) = best_size(1, 1_000_000, 24, edge).unwrap();
        assert!(
            (size as i128 - 1_000).abs() <= 5,
            "global peak at 1_000, got {size}"
        );
        assert!(value > 4_999_000);
    }

    #[test]
    fn respects_depth_limits() {
        // Edge keeps rising but only 10_000 is executable.
        let edge = |x: u64| (x <= 10_000).then_some(x as i128);
        let (size, value) = best_size(1, 1_000_000, 24, edge).unwrap();
        assert!(
            size <= 10_000 && size >= 9_990,
            "should push to the depth limit, got {size}"
        );
        assert_eq!(value, size as i128);
    }

    #[test]
    fn nothing_executable_returns_none() {
        assert_eq!(best_size(1, 1_000, 8, |_| None), None);
        assert_eq!(
            best_size(0, 1_000, 8, |x| Some(x as i128)),
            None,
            "zero lower bound is invalid"
        );
    }
}
