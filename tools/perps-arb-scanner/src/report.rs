//! Summaries over recorded signals: how often each route showed an edge, how big,
//! and how long each episode lasted. Episodes matter more than raw counts because
//! a scanner re-emits a persisting edge every time its inputs change.

use crate::radar::{Settlement, Signal};
use anyhow::{Context, Result};
use rust_decimal::Decimal;
use serde::Serialize;
use std::{
    collections::BTreeMap,
    fs,
    io::{BufRead, BufReader},
    path::Path,
    str::FromStr,
};

/// Signals on the same route closer together than the gap belong to one episode.
/// The gap must exceed the lane's scan interval, or every tick looks like a new episode:
/// the Solana lane scans every 50 ms, the stock lane every 15 s by default.
pub fn default_episode_gap_ms(lane: &str) -> u64 {
    if lane == crate::stocks::LANE {
        45_000
    } else {
        5_000
    }
}

#[derive(Debug, Serialize, PartialEq)]
pub struct RouteSummary {
    pub lane: String,
    pub market: String,
    pub buy_venue: String,
    pub sell_venue: String,
    pub settlement: Settlement,
    pub signals: u64,
    pub episodes: u64,
    pub longest_episode_ms: u64,
    pub max_gross_edge_bps: String,
    pub median_gross_edge_bps: String,
    pub signals_with_net_edge: u64,
    pub first_seen_unix_ms: u64,
    pub last_seen_unix_ms: u64,
}

#[derive(Debug, Serialize)]
pub struct Report {
    pub signals: u64,
    pub unreadable_lines: u64,
    pub routes: Vec<RouteSummary>,
}

pub fn summarize(signals: &[Signal], episode_gap_ms: Option<u64>) -> Report {
    let mut groups: BTreeMap<(String, String, String, String), Vec<&Signal>> = BTreeMap::new();
    for signal in signals {
        groups
            .entry((
                signal.lane.clone(),
                signal.market.clone(),
                signal.buy_venue.clone(),
                signal.sell_venue.clone(),
            ))
            .or_default()
            .push(signal);
    }
    let mut routes: Vec<RouteSummary> = groups
        .into_iter()
        .map(|((lane, market, buy_venue, sell_venue), mut group)| {
            group.sort_by_key(|signal| signal.observed_at_unix_ms);
            let mut edges: Vec<Decimal> = group
                .iter()
                .filter_map(|signal| Decimal::from_str(&signal.gross_edge_bps).ok())
                .collect();
            edges.sort();
            let gap = episode_gap_ms.unwrap_or_else(|| default_episode_gap_ms(&lane));
            let (episodes, longest) = episodes(&group, gap);
            RouteSummary {
                lane,
                market,
                buy_venue,
                sell_venue,
                settlement: group[0].settlement,
                signals: group.len() as u64,
                episodes,
                longest_episode_ms: longest,
                max_gross_edge_bps: edges
                    .last()
                    .map(|e| e.normalize().to_string())
                    .unwrap_or_default(),
                median_gross_edge_bps: edges
                    .get(edges.len() / 2)
                    .map(|e| e.normalize().to_string())
                    .unwrap_or_default(),
                signals_with_net_edge: group
                    .iter()
                    .filter(|signal| signal.net_edge_quote.is_some())
                    .count() as u64,
                first_seen_unix_ms: group[0].observed_at_unix_ms,
                last_seen_unix_ms: group[group.len() - 1].observed_at_unix_ms,
            }
        })
        .collect();
    routes.sort_by(|a, b| b.episodes.cmp(&a.episodes).then(b.signals.cmp(&a.signals)));
    Report {
        signals: signals.len() as u64,
        unreadable_lines: 0,
        routes,
    }
}

/// Episodes are counted per route key (route + size) so different sizes on the
/// same route do not merge into one long episode.
fn episodes(group: &[&Signal], gap_ms: u64) -> (u64, u64) {
    let mut by_key: BTreeMap<&str, Vec<u64>> = BTreeMap::new();
    for signal in group {
        by_key
            .entry(signal.route_key.as_str())
            .or_default()
            .push(signal.observed_at_unix_ms);
    }
    let mut count = 0;
    let mut longest = 0;
    for times in by_key.values() {
        let mut start = times[0];
        let mut previous = times[0];
        count += 1;
        for &time in &times[1..] {
            if time.saturating_sub(previous) > gap_ms {
                longest = longest.max(previous - start);
                count += 1;
                start = time;
            }
            previous = time;
        }
        longest = longest.max(previous - start);
    }
    (count, longest)
}

/// Reads every `signals-*.jsonl` file in `dir` (or a single file).
pub fn load(path: &Path) -> Result<(Vec<Signal>, u64)> {
    let files: Vec<_> = if path.is_dir() {
        let mut files: Vec<_> = fs::read_dir(path)
            .with_context(|| format!("reading {}", path.display()))?
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .filter(|file| {
                file.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with("signals-") && name.ends_with(".jsonl"))
            })
            .collect();
        files.sort();
        files
    } else {
        vec![path.to_path_buf()]
    };
    let mut signals = Vec::new();
    let mut unreadable = 0;
    for file in files {
        let reader = BufReader::new(
            fs::File::open(&file).with_context(|| format!("opening {}", file.display()))?,
        );
        for line in reader.lines() {
            let line = line?;
            if line.trim().is_empty() {
                continue;
            }
            match serde_json::from_str::<Signal>(&line) {
                Ok(signal) => signals.push(signal),
                // A crash mid-write can leave one torn final line; count it rather than abort.
                Err(_) => unreadable += 1,
            }
        }
    }
    Ok((signals, unreadable))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(time: u64, key: &str, bps: &str) -> Signal {
        Signal {
            observed_at_unix_ms: time,
            lane: "stocks".to_owned(),
            market: "AAPL".to_owned(),
            route_key: key.to_owned(),
            buy_venue: "rh".to_owned(),
            sell_venue: "hl".to_owned(),
            settlement: Settlement::BasisHedge,
            base_size: "1".to_owned(),
            quote_symbol: "USD".to_owned(),
            buy_cost_quote: "1".to_owned(),
            sell_proceeds_quote: "1".to_owned(),
            gross_edge_quote: "0".to_owned(),
            gross_edge_bps: bps.to_owned(),
            net_edge_quote: None,
            status: "indicative".to_owned(),
            max_data_age_ms: None,
            agent_assessment: None,
            detail: serde_json::Value::Null,
        }
    }

    #[test]
    fn episodes_split_on_gaps_and_track_the_longest() {
        let signals = vec![
            at(0, "k", "10"),
            at(1_000, "k", "30"),
            at(3_000, "k", "20"),
            // gap of 17s > 5s starts a second, single-signal episode
            at(20_000, "k", "5"),
        ];
        let report = summarize(&signals, Some(5_000));
        let route = &report.routes[0];
        assert_eq!(route.signals, 4);
        assert_eq!(route.episodes, 2);
        assert_eq!(route.longest_episode_ms, 3_000);
        assert_eq!(route.max_gross_edge_bps, "30");
        assert_eq!(route.median_gross_edge_bps, "20");
    }

    #[test]
    fn different_sizes_are_separate_episodes() {
        let signals = vec![at(0, "size-1", "10"), at(100, "size-5", "10")];
        let report = summarize(&signals, Some(5_000));
        assert_eq!(report.routes[0].episodes, 2);
    }

    #[test]
    fn stock_lane_default_gap_spans_its_scan_interval() {
        // Three consecutive 15 s stock-lane ticks are one persisting episode.
        let signals = vec![at(0, "k", "1"), at(15_000, "k", "1"), at(30_000, "k", "1")];
        let mut stock_signals = signals.clone();
        for signal in &mut stock_signals {
            signal.lane = crate::stocks::LANE.to_owned();
        }
        assert_eq!(summarize(&stock_signals, None).routes[0].episodes, 1);
        assert_eq!(
            summarize(&signals, None).routes[0].episodes,
            3,
            "other lanes keep the 5 s gap"
        );
    }

    #[test]
    fn load_skips_a_torn_line() {
        let dir = std::env::temp_dir().join(format!("report-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let good = serde_json::to_string(&at(5, "k", "1")).unwrap();
        fs::write(
            dir.join("signals-2026-09-30.jsonl"),
            format!("{good}\n{{\"torn\n"),
        )
        .unwrap();
        fs::write(dir.join("unrelated.txt"), "ignored").unwrap();
        let (signals, unreadable) = load(&dir).unwrap();
        assert_eq!(signals.len(), 1);
        assert_eq!(unreadable, 1);
        let _ = fs::remove_dir_all(&dir);
    }
}
