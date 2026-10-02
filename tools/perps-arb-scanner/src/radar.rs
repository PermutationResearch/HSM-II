//! Venue-neutral signal model shared by every scanner lane.
//!
//! Lanes (Solana CEX↔DEX, Robinhood Chain stock tokens) publish `Signal`s here.
//! The radar keeps a bounded in-memory history for the HTTP API, fans signals
//! out to live subscribers, appends them to a daily JSONL file for later review,
//! and tracks per-venue health so the dashboard can show why a lane is quiet.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, VecDeque},
    fs::{self, OpenOptions},
    io::Write,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::sync::broadcast;

/// How the two legs of a route settle. This is the most important risk label:
/// only `Atomic` routes can be made riskless by a profit guard.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Settlement {
    /// Both legs execute in one transaction on one chain; a revert guard can enforce profit.
    Atomic,
    /// Same asset on two venues; both legs need prefunded inventory and can fail independently.
    PrefundedTwoLeg,
    /// Different instruments or issuers (spot token vs perp, issuer A vs issuer B).
    /// The edge is a basis that can widen; it is a hedge trade, not arbitrage.
    BasisHedge,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Signal {
    pub observed_at_unix_ms: u64,
    pub lane: String,
    pub market: String,
    /// Stable identity of the route and size, used to collapse repeats.
    pub route_key: String,
    pub buy_venue: String,
    pub sell_venue: String,
    pub settlement: Settlement,
    pub base_size: String,
    pub quote_symbol: String,
    pub buy_cost_quote: String,
    pub sell_proceeds_quote: String,
    pub gross_edge_quote: String,
    pub gross_edge_bps: String,
    /// `None` whenever any fee or cost input is unknown; never assumed zero.
    pub net_edge_quote: Option<String>,
    pub status: String,
    pub max_data_age_ms: u64,
    /// Lane-specific record with every input used to compute the edge.
    pub detail: Value,
}

#[derive(Debug, Clone, Serialize)]
pub struct VenueHealth {
    pub venue: String,
    pub ok: bool,
    pub message: String,
    pub updated_at_unix_ms: u64,
}

pub struct Radar {
    history: Mutex<VecDeque<Signal>>,
    capacity: usize,
    health: Mutex<BTreeMap<String, VenueHealth>>,
    sender: broadcast::Sender<Signal>,
    record_dir: Option<PathBuf>,
    print_stdout: bool,
    started_at_unix_ms: u64,
    published: Mutex<u64>,
    strategies: crate::strategy::StrategyBoard,
    /// Recent dry-run executor results (Solana and Robinhood Chain), newest last.
    dry_runs: Mutex<VecDeque<Value>>,
    /// Reference data that is not a strategy (per-LST pool profiles, ...), by key.
    datasets: Mutex<BTreeMap<String, Value>>,
}

/// Dry-run records kept in memory for the API; QuestDB and the WAL keep them all.
const DRY_RUN_HISTORY: usize = 200;

impl Radar {
    pub fn new(capacity: usize, record_dir: Option<PathBuf>, print_stdout: bool) -> Arc<Self> {
        let (sender, _) = broadcast::channel(1_024);
        Arc::new(Self {
            history: Mutex::new(VecDeque::with_capacity(capacity)),
            capacity: capacity.max(1),
            health: Mutex::new(BTreeMap::new()),
            sender,
            record_dir,
            print_stdout,
            started_at_unix_ms: now_unix_ms(),
            published: Mutex::new(0),
            strategies: crate::strategy::StrategyBoard::default(),
            dry_runs: Mutex::new(VecDeque::with_capacity(DRY_RUN_HISTORY)),
            datasets: Mutex::new(BTreeMap::new()),
        })
    }

    pub fn publish(&self, signal: Signal) {
        if self.print_stdout {
            if let Ok(line) = serde_json::to_string(&signal) {
                println!("{line}");
            }
        }
        if let Some(dir) = &self.record_dir {
            if let Err(error) = append_jsonl(dir, &signal) {
                eprintln!("signal recorder failed: {error:#}");
            }
        }
        {
            let mut history = lock(&self.history);
            if history.len() == self.capacity {
                history.pop_front();
            }
            history.push_back(signal.clone());
        }
        *lock(&self.published) += 1;
        // No subscribers is normal when the dashboard is closed.
        let _ = self.sender.send(signal);
    }

    pub fn set_health(&self, venue: &str, ok: bool, message: impl Into<String>) {
        lock(&self.health).insert(
            venue.to_owned(),
            VenueHealth {
                venue: venue.to_owned(),
                ok,
                message: message.into(),
                updated_at_unix_ms: now_unix_ms(),
            },
        );
    }

    pub fn recent(&self, limit: usize, lane: Option<&str>) -> Vec<Signal> {
        lock(&self.history)
            .iter()
            .rev()
            .filter(|signal| lane.is_none_or(|lane| signal.lane == lane))
            .take(limit)
            .cloned()
            .collect()
    }

    pub fn set_strategy(&self, snapshot: crate::strategy::StrategySnapshot) {
        self.strategies.set(snapshot);
    }

    pub fn strategies(&self) -> Vec<crate::strategy::StrategySnapshot> {
        self.strategies.all()
    }

    /// Keeps one dry-run executor result for `/v1/dry-runs` and the MCP tool.
    pub fn record_dry_run(&self, chain: &str, record: Value) {
        let mut runs = lock(&self.dry_runs);
        if runs.len() == DRY_RUN_HISTORY {
            runs.pop_front();
        }
        runs.push_back(serde_json::json!({
            "chain": chain,
            "recorded_at_unix_ms": now_unix_ms(),
            "record": record,
        }));
    }

    /// Newest first, optionally for one chain (`solana`, `robinhood_chain`).
    pub fn dry_runs(&self, limit: usize, chain: Option<&str>) -> Vec<Value> {
        lock(&self.dry_runs)
            .iter()
            .rev()
            .filter(|run| chain.is_none_or(|chain| run["chain"] == chain))
            .take(limit)
            .cloned()
            .collect()
    }

    pub fn set_dataset(&self, key: impl Into<String>, value: Value) {
        lock(&self.datasets).insert(key.into(), value);
    }

    /// Atomically replaces the datasets with the given key prefix.
    pub fn replace_datasets(
        &self,
        prefix: &str,
        values: impl IntoIterator<Item = (String, Value)>,
    ) {
        let mut datasets = lock(&self.datasets);
        datasets.retain(|key, _| !key.starts_with(prefix));
        datasets.extend(values);
    }

    /// Every dataset whose key starts with `prefix`, in key order.
    pub fn datasets(&self, prefix: &str) -> Vec<Value> {
        lock(&self.datasets)
            .range(prefix.to_owned()..)
            .take_while(|(key, _)| key.starts_with(prefix))
            .map(|(_, value)| value.clone())
            .collect()
    }

    pub fn health(&self) -> Vec<VenueHealth> {
        lock(&self.health).values().cloned().collect()
    }

    pub fn published_count(&self) -> u64 {
        *lock(&self.published)
    }

    pub fn started_at_unix_ms(&self) -> u64 {
        self.started_at_unix_ms
    }

    pub fn record_dir(&self) -> Option<&PathBuf> {
        self.record_dir.as_ref()
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Signal> {
        self.sender.subscribe()
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn append_jsonl(dir: &PathBuf, signal: &Signal) -> Result<()> {
    fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let day = utc_day(signal.observed_at_unix_ms);
    let path = dir.join(format!("signals-{day}.jsonl"));
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .with_context(|| format!("opening {}", path.display()))?;
    let mut line = serde_json::to_vec(signal)?;
    line.push(b'\n');
    file.write_all(&line)
        .with_context(|| format!("writing {}", path.display()))
}

pub fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or_default()
}

/// `YYYY-MM-DD` in UTC without a calendar dependency (civil-from-days, Howard Hinnant).
pub fn utc_day(unix_ms: u64) -> String {
    let days = (unix_ms / 86_400_000) as i64;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn signal(lane: &str, key: &str) -> Signal {
        Signal {
            observed_at_unix_ms: 1_790_000_000_000,
            lane: lane.to_owned(),
            market: "AAPL".to_owned(),
            route_key: key.to_owned(),
            buy_venue: "a".to_owned(),
            sell_venue: "b".to_owned(),
            settlement: Settlement::Atomic,
            base_size: "1".to_owned(),
            quote_symbol: "USD".to_owned(),
            buy_cost_quote: "100".to_owned(),
            sell_proceeds_quote: "101".to_owned(),
            gross_edge_quote: "1".to_owned(),
            gross_edge_bps: "100".to_owned(),
            net_edge_quote: None,
            status: "indicative".to_owned(),
            max_data_age_ms: 10,
            detail: Value::Null,
        }
    }

    #[test]
    fn utc_day_matches_known_dates() {
        assert_eq!(utc_day(0), "1970-01-01");
        assert_eq!(utc_day(951_782_400_000), "2000-02-29", "leap day");
        assert_eq!(utc_day(1_790_726_400_000), "2026-09-30");
    }

    #[test]
    fn history_is_bounded_newest_first_and_lane_filtered() {
        let radar = Radar::new(2, None, false);
        radar.publish(signal("solana", "1"));
        radar.publish(signal("stocks", "2"));
        radar.publish(signal("solana", "3"));
        let keys: Vec<_> = radar
            .recent(10, None)
            .into_iter()
            .map(|s| s.route_key)
            .collect();
        assert_eq!(keys, ["3", "2"], "oldest entry must be evicted at capacity");
        let solana: Vec<_> = radar
            .recent(10, Some("solana"))
            .into_iter()
            .map(|s| s.route_key)
            .collect();
        assert_eq!(solana, ["3"]);
        assert_eq!(radar.published_count(), 3);
    }

    #[test]
    fn recorder_appends_one_json_line_per_signal() {
        let dir = std::env::temp_dir().join(format!("radar-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let radar = Radar::new(4, Some(dir.clone()), false);
        radar.publish(signal("stocks", "a"));
        radar.publish(signal("stocks", "b"));
        let text = fs::read_to_string(dir.join("signals-2026-09-21.jsonl"))
            .expect("recorder writes a file named for the signal's UTC day");
        let keys: Vec<String> = text
            .lines()
            .map(|line| serde_json::from_str::<Signal>(line).unwrap().route_key)
            .collect();
        assert_eq!(keys, ["a", "b"]);
        let _ = fs::remove_dir_all(&dir);
    }
}
