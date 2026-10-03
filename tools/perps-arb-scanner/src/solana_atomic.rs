//! Solana atomic pool↔pool lane: the same pair across Meteora DLMM, Pump AMM,
//! Raydium CPMM, Raydium CLMM and Orca Whirlpool pools, priced with exact per-venue quote math, the
//! best buy/sell pool pair and size found by `atomic::find_routes`, then gated
//! by `atomic::SubmitPolicy` (fresh state, edge above fee + tip + margin).
//!
//! Read-only: it publishes signals with the submit decision attached; it does
//! not build or send transactions.
//!
//! State source: HTTP polling every `poll_ms`, or, when `grpc_url` (default
//! `SOLANA_GRPC_URL`) is set, a Yellowstone gRPC account stream. Streaming scans
//! are event-driven: a pair is rescanned `debounce_ms` after the first update to
//! any account its last scan read (Clock sysvar excluded), plus a full rescan
//! every `safety_tick_ms`.

use crate::sol_dry_run::{ExecCandidate, ExecHook};
use crate::{
    atomic::{find_routes, AtomicRoute, Decision, PoolQuoter, SubmitPolicy},
    config::{parse_nonnegative, to_raw_amount},
    meteora::RpcClient,
    radar::{now_unix_ms, Radar, Settlement, Signal},
    replay::AccountRecorder,
    solana_venues::{jupiter_direct_quote, load_pool, Pair, SolVenue, JUPITER_QUOTE_URL},
    wal::{EventBody, Sequencer},
    yellowstone::{AccountStream, StreamConfig},
};
use anyhow::{bail, ensure, Context, Result};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::json;
use solana_sdk::pubkey::Pubkey;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    str::FromStr,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::{broadcast::error::RecvError, mpsc};

pub const LANE: &str = "solana_atomic";
const WSOL: &str = "So11111111111111111111111111111111111111112";
const USDC: &str = "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v";

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct SolanaAtomicConfig {
    /// Defaults to `SOLANA_RPC_URL` or the public mainnet endpoint.
    pub rpc_url: String,
    pub poll_ms: u64,
    pub jupiter_url: String,
    pub pairs: Vec<AtomicPairConfig>,
    pub policy: PolicyConfig,
    /// Yellowstone gRPC endpoint. Defaults to `SOLANA_GRPC_URL`; the optional
    /// `x-token` is read only from `SOLANA_GRPC_TOKEN`.
    pub grpc_url: Option<String>,
    /// Streaming: coalescing window after a pair's first account update.
    pub debounce_ms: u64,
    /// Streaming: full rescan of every pair at this interval.
    pub safety_tick_ms: u64,
    /// Build and simulate (never send) the transaction for every submit decision.
    pub exec_dry_run: Option<crate::sol_dry_run::ExecDryRunConfig>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct AtomicPairConfig {
    pub name: String,
    pub base_mint: String,
    pub quote_mint: String,
    pub base_decimals: u8,
    pub quote_decimals: u8,
    /// Size search range, in quote units (decimal).
    pub min_quote_in: String,
    pub max_quote_in: String,
    #[serde(default = "default_grid_points")]
    pub grid_points: usize,
    /// Explicit pools. When empty, pools are discovered through Jupiter's
    /// single-venue quotes on each venue in `venues`.
    #[serde(default)]
    pub pools: Vec<PoolEntry>,
    #[serde(default = "all_venues")]
    pub venues: Vec<SolVenue>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct PoolEntry {
    pub venue: SolVenue,
    pub address: String,
}

/// Costs are in lamports and converted to the pair's quote token each tick:
/// directly when the quote is WSOL, through the pair's own pools when the base is WSOL.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct PolicyConfig {
    /// Base signature fee plus priority fee for the arbitrage transaction.
    pub tx_fee_lamports: u64,
    pub tip_share_bps: u64,
    /// Configured tip floor; the effective floor is at least 1,000,000 lamports
    /// because the lane builds the default Helius Sender dual-route payload.
    pub min_tip_lamports: u64,
    pub safety_margin_lamports: u64,
    pub max_state_age_slots: u64,
}

impl Default for PolicyConfig {
    fn default() -> Self {
        Self {
            tx_fee_lamports: 10_000,
            tip_share_bps: 5_000,
            min_tip_lamports: 1_000,
            safety_margin_lamports: 0,
            max_state_age_slots: 2,
        }
    }
}

fn default_grid_points() -> usize {
    24
}

fn all_venues() -> Vec<SolVenue> {
    SolVenue::ALL.to_vec()
}

impl Default for SolanaAtomicConfig {
    fn default() -> Self {
        Self {
            rpc_url: std::env::var("SOLANA_RPC_URL")
                .ok()
                .filter(|url| !url.trim().is_empty())
                .unwrap_or_else(|| "https://api.mainnet-beta.solana.com".to_owned()),
            // The public RPC tolerates roughly one pool refresh per second.
            poll_ms: 5_000,
            jupiter_url: JUPITER_QUOTE_URL.to_owned(),
            pairs: vec![AtomicPairConfig {
                name: "SOL_USDC".to_owned(),
                base_mint: WSOL.to_owned(),
                quote_mint: USDC.to_owned(),
                base_decimals: 9,
                quote_decimals: 6,
                min_quote_in: "1".to_owned(),
                max_quote_in: "20000".to_owned(),
                grid_points: default_grid_points(),
                pools: Vec::new(),
                venues: all_venues(),
            }],
            policy: PolicyConfig::default(),
            grpc_url: std::env::var(crate::yellowstone::GRPC_URL_ENV)
                .ok()
                .filter(|url| !url.trim().is_empty()),
            debounce_ms: 20,
            safety_tick_ms: 5_000,
            exec_dry_run: None,
        }
    }
}

pub struct PairRuntime {
    config: AtomicPairConfig,
    pair: Pair,
    min_quote_in: u64,
    max_quote_in: u64,
    pools: Vec<(SolVenue, Pubkey)>,
    /// Live dry-run hook: the simulated trader and the executor's queue. Never set
    /// during replay, so replay cannot trigger simulations.
    exec: Option<ExecHook>,
}

/// What a replay needs to rebuild a lane: pair configs with their resolved pools.
#[derive(Debug, Serialize, Deserialize)]
pub struct ReplayLaneConfig {
    pub pairs: Vec<AtomicPairConfig>,
    pub policy: PolicyConfig,
}

impl ReplayLaneConfig {
    pub fn into_runtime(self) -> Result<(Vec<PairRuntime>, PolicyConfig)> {
        let pairs = self
            .pairs
            .into_iter()
            .map(PairRuntime::new)
            .collect::<Result<Vec<_>>>()?;
        Ok((pairs, self.policy))
    }
}

impl PairRuntime {
    pub fn name(&self) -> &str {
        &self.config.name
    }

    pub fn pools(&self) -> &[(SolVenue, Pubkey)] {
        &self.pools
    }

    pub fn pair(&self) -> &Pair {
        &self.pair
    }

    pub fn new(config: AtomicPairConfig) -> Result<Self> {
        let pair = Pair {
            base_mint: Pubkey::from_str(&config.base_mint).context("base_mint")?,
            quote_mint: Pubkey::from_str(&config.quote_mint).context("quote_mint")?,
            base_decimals: config.base_decimals,
            quote_decimals: config.quote_decimals,
        };
        let raw = |value: &str, name: &str| -> Result<u64> {
            to_raw_amount(parse_nonnegative(value, name)?, config.quote_decimals)
                .with_context(|| format!("{name} has more precision than the quote token"))
        };
        let min_quote_in = raw(&config.min_quote_in, "min_quote_in")?;
        let max_quote_in = raw(&config.max_quote_in, "max_quote_in")?;
        ensure!(
            min_quote_in > 0 && max_quote_in >= min_quote_in,
            "{}: need 0 < min_quote_in <= max_quote_in",
            config.name
        );
        let pools = config
            .pools
            .iter()
            .map(|entry| Ok((entry.venue, Pubkey::from_str(&entry.address)?)))
            .collect::<Result<Vec<_>>>()?;
        Ok(Self {
            config,
            pair,
            min_quote_in,
            max_quote_in,
            pools,
            exec: None,
        })
    }

    /// Asks Jupiter which pool it routes through on each venue at a small and a
    /// large size, in both directions. Discovery only; quotes come from our math.
    pub async fn discover(&mut self, http: &reqwest::Client, jupiter_url: &str) {
        let mut found: Vec<(SolVenue, Pubkey)> = Vec::new();
        // A pump token's canonical pool is derived from its mint; no lookup needed.
        let wsol = Pubkey::from_str(WSOL).expect("constant WSOL mint");
        if self.config.venues.contains(&SolVenue::PumpAmm) && self.pair.quote_mint == wsol {
            if let Ok(pool) = crate::pump_amm::canonical_pool(&self.pair.base_mint) {
                found.push((SolVenue::PumpAmm, pool));
            }
        }
        let probes: Vec<(SolVenue, u64)> = self
            .config
            .venues
            .iter()
            .flat_map(|venue| {
                [self.min_quote_in.max(1), self.max_quote_in].map(|amount| (*venue, amount))
            })
            .collect();
        for (venue, amount) in probes {
            let quote = jupiter_direct_quote(
                http,
                jupiter_url,
                venue,
                &self.pair.quote_mint,
                &self.pair.base_mint,
                amount,
            )
            .await;
            // Jupiter's free tier rate-limits bursts.
            tokio::time::sleep(Duration::from_millis(1_100)).await;
            let Ok(quote) = quote else { continue };
            if !found.contains(&(venue, quote.pool)) {
                found.push((venue, quote.pool));
            }
        }
        eprintln!(
            "{}: discovered {} pool(s): {}",
            self.config.name,
            found.len(),
            found
                .iter()
                .map(|(venue, pool)| format!("{venue:?}:{pool}"))
                .collect::<Vec<_>>()
                .join(", ")
        );
        self.pools = found;
    }
}

/// Converts raw quote units to lamports (inverse of `lamports_to_quote`).
fn quote_to_lamports(quote: u64, pair: &Pair, pools: &[Box<dyn PoolQuoter>]) -> Option<u64> {
    let one_sol = 1_000_000_000_u64;
    let per_sol = lamports_to_quote(one_sol, pair, pools).filter(|value| *value > 0)?;
    let numerator = u128::from(quote) * u128::from(one_sol);
    let denominator = u128::from(per_sol);
    u64::try_from(numerator.div_ceil(denominator)).ok()
}

/// Converts a lamport cost to raw quote units for this pair, if possible.
fn lamports_to_quote(lamports: u64, pair: &Pair, pools: &[Box<dyn PoolQuoter>]) -> Option<u64> {
    let wsol = Pubkey::from_str(WSOL).ok()?;
    if pair.quote_mint == wsol {
        return Some(lamports);
    }
    if pair.base_mint != wsol || lamports == 0 {
        return (lamports == 0).then_some(0);
    }
    // Value the lamports at the best pool's sell price for 1 SOL (conservative
    // enough for costs; slippage on 1 SOL is negligible in the pools we trade).
    let one_sol = 1_000_000_000_u64;
    let best = pools
        .iter()
        .filter_map(|pool| pool.quote_exact_in(true, one_sol))
        .max()?;
    let numerator = u128::from(lamports) * u128::from(best);
    u64::try_from(numerator.div_ceil(u128::from(one_sol))).ok()
}

fn net_after_modeled_costs(gross: i128, transaction_fee: u64, relay_tip: u64) -> Option<i128> {
    gross
        .checked_sub(i128::from(transaction_fee))?
        .checked_sub(i128::from(relay_tip))
}

fn policy_in_quote(
    config: &PolicyConfig,
    pair: &Pair,
    pools: &[Box<dyn PoolQuoter>],
) -> Option<SubmitPolicy> {
    Some(SubmitPolicy {
        tx_fee: lamports_to_quote(config.tx_fee_lamports, pair, pools)?,
        tip_share_bps: config.tip_share_bps,
        // This lane builds both Jito and the default Helius Sender dual-route
        // dry-run payloads. Use Sender's larger floor for the shared gate.
        min_tip: lamports_to_quote(
            config
                .min_tip_lamports
                .max(crate::sol_exec::SENDER_MIN_TIP_LAMPORTS),
            pair,
            pools,
        )?,
        safety_margin: lamports_to_quote(config.safety_margin_lamports, pair, pools)?,
        max_state_age_slots: config.max_state_age_slots,
    })
}

/// `lines` (optional) receives QuestDB ILP lines for `atomic_latency`.
pub async fn run(
    config: SolanaAtomicConfig,
    radar: Arc<Radar>,
    sequencer: Option<Sequencer>,
    lines: Option<mpsc::Sender<String>>,
) -> Result<()> {
    ensure!(
        config.poll_ms >= 200,
        "solana_atomic.poll_ms must be at least 200"
    );
    let grpc_url = config.grpc_url.clone().filter(|url| !url.trim().is_empty());
    let stream = match &grpc_url {
        Some(url) => {
            ensure!(
                config.debounce_ms >= 1 && config.safety_tick_ms >= 200,
                "solana_atomic needs debounce_ms >= 1 and safety_tick_ms >= 200"
            );
            let x_token = std::env::var(crate::yellowstone::GRPC_TOKEN_ENV)
                .ok()
                .filter(|token| !token.trim().is_empty());
            // Plain HTTP client for keys the stream has not confirmed.
            let fetcher = Arc::new(RpcClient::new(config.rpc_url.clone())?);
            Some(AccountStream::spawn(
                StreamConfig {
                    url: url.clone(),
                    x_token,
                },
                fetcher,
            ))
        }
        None => None,
    };
    let mut rpc = match &stream {
        Some(stream) => RpcClient::streaming(config.rpc_url.clone(), stream.clone())?,
        None => RpcClient::new(config.rpc_url.clone())?,
    };
    if let Some(sequencer) = &sequencer {
        rpc = rpc.with_recorder(Arc::new(AccountRecorder::new(sequencer.clone())));
    }
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()?;
    let mut pairs = config
        .pairs
        .iter()
        .cloned()
        .map(PairRuntime::new)
        .collect::<Result<Vec<_>>>()?;
    ensure!(!pairs.is_empty(), "solana_atomic needs at least one pair");
    for pair in &mut pairs {
        if pair.pools.is_empty() {
            pair.discover(&http, &config.jupiter_url).await;
        }
        radar.set_health(
            &format!("atomic {}", pair.config.name),
            pair.pools.len() >= 2,
            format!("{} pools", pair.pools.len()),
        );
    }
    if let Some(sequencer) = &sequencer {
        // Resolved pools are recorded as explicit entries so replay never needs Jupiter.
        let resolved = ReplayLaneConfig {
            pairs: pairs
                .iter()
                .map(|pair| AtomicPairConfig {
                    pools: pair
                        .pools
                        .iter()
                        .map(|(venue, address)| PoolEntry {
                            venue: *venue,
                            address: address.to_string(),
                        })
                        .collect(),
                    ..pair.config.clone()
                })
                .collect(),
            policy: config.policy.clone(),
        };
        sequencer.record(
            LANE,
            0,
            EventBody::LaneConfig {
                lane: LANE.to_owned(),
                config_json: serde_json::to_string(&resolved)?,
            },
        );
    }
    if let Some(exec) = config
        .exec_dry_run
        .clone()
        .filter(|exec| !exec.simulate_as.trim().is_empty())
    {
        let http_rpc = RpcClient::new(config.rpc_url.clone())?;
        let queue = crate::sol_dry_run::spawn(
            exec.clone(),
            http_rpc.clone(),
            radar.clone(),
            sequencer.clone(),
            lines.clone(),
        );
        for pair in &mut pairs {
            let trader = crate::sol_dry_run::trader(
                &http_rpc,
                &exec.simulate_as,
                pair.pair.base_mint,
                pair.pair.quote_mint,
            )
            .await
            .with_context(|| format!("exec dry-run trader for {}", pair.config.name))?;
            let mut venues: Vec<SolVenue> = pair.pools.iter().map(|(venue, _)| *venue).collect();
            venues.dedup();
            let lookup_tables = crate::sol_dry_run::lookup_tables(
                &http_rpc,
                &http,
                &config.jupiter_url,
                &venues,
                pair.pair.base_mint,
                pair.pair.quote_mint,
                [pair.min_quote_in, pair.max_quote_in],
                &trader.owner,
            )
            .await?;
            eprintln!(
                "{}: dry-run uses {} public lookup table(s) ({} addresses)",
                pair.config.name,
                lookup_tables.len(),
                lookup_tables
                    .iter()
                    .map(|table| table.addresses.len())
                    .sum::<usize>()
            );
            pair.exec = Some(ExecHook {
                trader,
                lookup_tables: Arc::new(lookup_tables),
                queue: queue.clone(),
            });
        }
        eprintln!("Solana atomic dry-run executor on: builds and simulates, never signs or sends");
    }
    let mut last_emitted: HashMap<String, (u64, u64)> = HashMap::new();
    if let Some(stream) = stream {
        eprintln!(
            "Solana atomic lane started in read-only streaming mode for {} pair(s)",
            pairs.len()
        );
        return run_streaming(
            &config,
            &pairs,
            &rpc,
            stream,
            &radar,
            sequencer.as_ref(),
            lines.as_ref(),
            &mut last_emitted,
        )
        .await;
    }
    let mut ticker = tokio::time::interval(Duration::from_millis(config.poll_ms));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    eprintln!(
        "Solana atomic lane started in read-only mode for {} pair(s)",
        pairs.len()
    );
    loop {
        ticker.tick().await;
        for pair in &pairs {
            if let Err(error) = scan_pair(
                &rpc,
                pair,
                &config.policy,
                &radar,
                &mut last_emitted,
                sequencer.as_ref(),
                now_unix_ms(),
            )
            .await
            {
                radar.set_health(
                    &format!("atomic {}", pair.config.name),
                    false,
                    format!("{error:#}"),
                );
            }
        }
    }
}

/// Event-driven scans over a Yellowstone account stream.
#[allow(clippy::too_many_arguments)]
async fn run_streaming(
    config: &SolanaAtomicConfig,
    pairs: &[PairRuntime],
    rpc: &RpcClient,
    stream: Arc<AccountStream>,
    radar: &Radar,
    sequencer: Option<&Sequencer>,
    lines: Option<&mpsc::Sender<String>>,
    last_emitted: &mut HashMap<String, (u64, u64)>,
) -> Result<()> {
    // Subscribed before the first scan, so no update after a read is missed.
    let mut changes = stream.changes();
    let mut deps = PairDeps::new(pairs.len());
    let mut debouncer = Debouncer::new(Duration::from_millis(config.debounce_ms));
    let mut safety = tokio::time::interval(Duration::from_millis(config.safety_tick_ms));
    safety.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        let deadline = debouncer
            .next_deadline()
            .map(tokio::time::Instant::from_std);
        tokio::select! {
            change = changes.recv() => match change {
                Ok(change) => {
                    for pair in deps.pairs_reading(&change.key) {
                        debouncer.mark(pair, change.received_at);
                    }
                }
                // Updates were dropped: rescan everything soon.
                Err(RecvError::Lagged(_)) => {
                    let now = Instant::now();
                    for pair in 0..pairs.len() {
                        debouncer.mark(pair, now);
                    }
                }
                Err(RecvError::Closed) => bail!("Yellowstone change feed closed"),
            },
            _ = tokio::time::sleep_until(deadline.unwrap_or_else(tokio::time::Instant::now)),
                if deadline.is_some() =>
            {
                for (index, trigger) in debouncer.take_due(Instant::now()) {
                    let (pair, scan_started) = (&pairs[index], Instant::now());
                    let (tracked, reads) = rpc.tracking_reads();
                    let result = scan_pair(
                        &tracked,
                        pair,
                        &config.policy,
                        radar,
                        last_emitted,
                        sequencer,
                        now_unix_ms(),
                    )
                    .await;
                    let decided_at = Instant::now();
                    deps.update(index, &reads, result.is_ok());
                    match result {
                        Ok(outcome) => send_line(
                            lines,
                            latency_line(pair.name(), &trigger, scan_started, decided_at, outcome.routes),
                        ),
                        Err(error) => report_scan_error(radar, pair, &error),
                    }
                }
            }
            _ = safety.tick() => {
                for (index, pair) in pairs.iter().enumerate() {
                    let (tracked, reads) = rpc.tracking_reads();
                    let result = scan_pair(
                        &tracked,
                        pair,
                        &config.policy,
                        radar,
                        last_emitted,
                        sequencer,
                        now_unix_ms(),
                    )
                    .await;
                    deps.update(index, &reads, result.is_ok());
                    if let Err(error) = result {
                        report_scan_error(radar, pair, &error);
                    }
                }
                let status = stream.status();
                let state = if status.live {
                    "live"
                } else if status.connected {
                    "stalled"
                } else {
                    "disconnected"
                };
                radar.set_health(
                    "yellowstone",
                    status.live,
                    format!(
                        "{state}; head slot {}; {} keys; {} HTTP reads; connection #{}",
                        status.head_slot, status.tracked_keys, status.http_reads, status.epoch,
                    ),
                );
            }
        }
    }
}

fn report_scan_error(radar: &Radar, pair: &PairRuntime, error: &anyhow::Error) {
    radar.set_health(
        &format!("atomic {}", pair.config.name),
        false,
        format!("{error:#}"),
    );
}

fn send_line(lines: Option<&mpsc::Sender<String>>, line: Option<String>) {
    if let (Some(lines), Some(line)) = (lines, line) {
        // Analytics is best-effort; a full queue drops the line.
        let _ = lines.try_send(line);
    }
}

/// `atomic_latency`: account-update receipt → route decision for one scan.
fn latency_line(
    pair: &str,
    trigger: &Pending,
    scan_started: Instant,
    decided_at: Instant,
    routes: u32,
) -> Option<String> {
    use crate::questdb::Field;
    let micros = |from: Instant, to: Instant| {
        Field::Int(
            i64::try_from(to.saturating_duration_since(from).as_micros()).unwrap_or(i64::MAX),
        )
    };
    crate::questdb::line(
        "atomic_latency",
        &[
            ("lane", LANE),
            ("pair", pair),
            ("trigger", "account_update"),
        ],
        &[
            ("latency_us", micros(trigger.first_received_at, decided_at)),
            ("queue_us", micros(trigger.first_received_at, scan_started)),
            ("scan_us", micros(scan_started, decided_at)),
            ("updates", Field::Int(i64::from(trigger.updates))),
            ("routes", Field::Int(i64::from(routes))),
        ],
        crate::wal::now_ns(),
    )
}

/// Which pairs read which accounts in their latest scan.
struct PairDeps {
    keys: Vec<HashSet<Pubkey>>,
    readers: HashMap<Pubkey, Vec<usize>>,
}

impl PairDeps {
    fn new(pairs: usize) -> Self {
        Self {
            keys: vec![HashSet::new(); pairs],
            readers: HashMap::new(),
        }
    }

    fn pairs_reading(&self, key: &Pubkey) -> Vec<usize> {
        self.readers.get(key).cloned().unwrap_or_default()
    }

    /// A successful scan replaces the pair's key set; a failed one only adds to it.
    fn update(&mut self, pair: usize, reads: &crate::meteora::ReadSet, replace: bool) {
        let reads = reads
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        // The Clock sysvar changes every slot; it is not a pool update.
        let mut keys: HashSet<Pubkey> = reads
            .iter()
            .copied()
            .filter(|key| *key != solana_sdk::sysvar::clock::ID)
            .collect();
        if !replace {
            keys.extend(self.keys[pair].iter().copied());
        }
        for key in &self.keys[pair] {
            if let Some(readers) = self.readers.get_mut(key) {
                readers.retain(|reader| *reader != pair);
            }
        }
        for key in &keys {
            self.readers.entry(*key).or_default().push(pair);
        }
        self.readers.retain(|_, readers| !readers.is_empty());
        self.keys[pair] = keys;
    }
}

/// Coalesced updates for one pair since its last scan.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Pending {
    pub first_received_at: Instant,
    pub updates: u32,
}

/// Fixed-window debounce: a pair is due `window` after its *first* pending
/// update; later updates join the window without postponing it, so a pool
/// that updates every few milliseconds cannot starve its own rescan.
pub(crate) struct Debouncer {
    window: Duration,
    pending: BTreeMap<usize, (Instant, Pending)>,
}

impl Debouncer {
    pub(crate) fn new(window: Duration) -> Self {
        Self {
            window,
            pending: BTreeMap::new(),
        }
    }

    pub(crate) fn mark(&mut self, pair: usize, received_at: Instant) {
        let window = self.window;
        let (due, pending) = self.pending.entry(pair).or_insert_with(|| {
            (
                received_at + window,
                Pending {
                    first_received_at: received_at,
                    updates: 0,
                },
            )
        });
        pending.updates += 1;
        if received_at < pending.first_received_at {
            pending.first_received_at = received_at;
            *due = received_at + window;
        }
    }

    pub(crate) fn next_deadline(&self) -> Option<Instant> {
        self.pending.values().map(|(due, _)| *due).min()
    }

    /// Removes and returns every pair due at `now`, earliest first.
    pub(crate) fn take_due(&mut self, now: Instant) -> Vec<(usize, Pending)> {
        let due: Vec<usize> = self
            .pending
            .iter()
            .filter(|(_, (due, _))| *due <= now)
            .map(|(pair, _)| *pair)
            .collect();
        let mut taken: Vec<(Instant, usize, Pending)> = due
            .into_iter()
            .filter_map(|pair| {
                self.pending
                    .remove(&pair)
                    .map(|(due, pending)| (due, pair, pending))
            })
            .collect();
        taken.sort_by_key(|(due, pair, _)| (*due, *pair));
        taken
            .into_iter()
            .map(|(_, pair, pending)| (pair, pending))
            .collect()
    }
}

/// Result of one tick, recorded in the WAL and recomputed by replay.
pub struct TickOutcome {
    pub digest: u64,
    pub routes: u32,
    /// Pool state came from a Yellowstone stream (else HTTP polling).
    pub streamed: bool,
}

/// Loads every pool of `pair`, finds routes, publishes signals. `observed_at_ms`
/// is the wall clock for live ticks and the recorded tick time during replay.
pub async fn scan_pair(
    rpc: &RpcClient,
    pair: &PairRuntime,
    policy_config: &PolicyConfig,
    radar: &Radar,
    last_emitted: &mut HashMap<String, (u64, u64)>,
    sequencer: Option<&Sequencer>,
    observed_at_ms: u64,
) -> Result<TickOutcome> {
    if let Some(sequencer) = sequencer {
        sequencer.record(
            LANE,
            0,
            EventBody::TickStart {
                lane: LANE.to_owned(),
                key: pair.config.name.clone(),
            },
        );
    }
    let started = Instant::now();
    let mut quoters: Vec<Box<dyn PoolQuoter>> = Vec::new();
    let mut failures = Vec::new();
    for (venue, pool) in &pair.pools {
        match load_pool(rpc, *venue, *pool, &pair.pair).await {
            Ok(quoter) => quoters.push(quoter),
            Err(error) => failures.push(format!("{venue:?} {pool}: {error:#}")),
        }
    }
    radar.set_health(
        &format!("atomic {}", pair.config.name),
        quoters.len() >= 2,
        if failures.is_empty() {
            format!("{} pools loaded", quoters.len())
        } else {
            format!("{} pools loaded; {}", quoters.len(), failures.join("; "))
        },
    );
    let load_us = started.elapsed().as_micros() as u64;
    let route_started = Instant::now();
    let mut outcome = TickOutcome {
        digest: quote_digest(pair, &quoters),
        routes: 0,
        streamed: rpc.is_streaming(),
    };
    if quoters.len() >= 2 {
        publish_routes(
            pair,
            &quoters,
            policy_config,
            radar,
            last_emitted,
            observed_at_ms,
            &mut outcome,
        );
    }
    if let Some(sequencer) = sequencer {
        let newest_slot = quoters.iter().map(|q| q.observed_slot()).max().unwrap_or(0);
        sequencer.record(
            LANE,
            newest_slot,
            EventBody::TickEnd {
                lane: LANE.to_owned(),
                key: pair.config.name.clone(),
                digest: outcome.digest,
                routes: outcome.routes,
                load_us,
                route_us: route_started.elapsed().as_micros() as u64,
            },
        );
    }
    Ok(outcome)
}

/// FNV-1a over every loaded pool's identity, slot and probe quotes in both
/// directions: equal digests mean replay saw exactly the live pool state.
fn quote_digest(pair: &PairRuntime, quoters: &[Box<dyn PoolQuoter>]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    let mut feed = |bytes: &[u8]| {
        for byte in bytes {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    };
    for quoter in quoters {
        feed(quoter.pool_address().as_bytes());
        feed(&quoter.observed_slot().to_le_bytes());
        for quote_in in [pair.min_quote_in, pair.max_quote_in] {
            let base = quoter.quote_exact_in(false, quote_in);
            feed(&base.unwrap_or(u64::MAX).to_le_bytes());
            let back = base.and_then(|base| quoter.quote_exact_in(true, base));
            feed(&back.unwrap_or(u64::MAX).to_le_bytes());
        }
    }
    hash
}

fn publish_routes(
    pair: &PairRuntime,
    quoters: &[Box<dyn PoolQuoter>],
    policy_config: &PolicyConfig,
    radar: &Radar,
    last_emitted: &mut HashMap<String, (u64, u64)>,
    observed_at_ms: u64,
    outcome: &mut TickOutcome,
) {
    let newest = quoters.iter().map(|q| q.observed_slot()).max().unwrap_or(0);
    let policy = policy_in_quote(policy_config, &pair.pair, quoters);
    let routes = find_routes(
        quoters,
        pair.min_quote_in,
        pair.max_quote_in,
        pair.config.grid_points,
        0,
    );
    outcome.routes = u32::try_from(routes.len()).unwrap_or(u32::MAX);
    publish_strategy(
        pair,
        quoters,
        routes.first(),
        radar,
        observed_at_ms,
        outcome.streamed,
    );
    for route in routes {
        let (buy, sell) = (&quoters[route.buy_index], &quoters[route.sell_index]);
        let age = newest.saturating_sub(buy.observed_slot().min(sell.observed_slot()));
        let decision = policy.as_ref().map(|policy| policy.decide(&route, age));
        let route_key = format!(
            "{}:{}:{}",
            pair.config.name,
            buy.pool_address(),
            sell.pool_address()
        );
        let fingerprint = (route.quote_in, route.quote_out);
        if last_emitted.get(&route_key) == Some(&fingerprint) {
            continue;
        }
        last_emitted.insert(route_key.clone(), fingerprint);
        if let (
            Some(Decision::Submit {
                tip, min_profit, ..
            }),
            Some(hook),
        ) = (&decision, &pair.exec)
        {
            match exec_candidate(
                pair,
                hook,
                &route,
                buy.as_ref(),
                sell.as_ref(),
                quoters,
                &route_key,
                *tip,
                *min_profit,
            ) {
                // A full queue drops the route: the next tick re-prices anyway.
                Ok(candidate) => {
                    let _ = hook.queue.try_send(candidate);
                }
                Err(error) => {
                    radar.set_health("exec dry-run", false, format!("{route_key}: {error:#}"))
                }
            }
        }
        radar.publish(signal(
            pair,
            &route,
            buy.as_ref(),
            sell.as_ref(),
            quoters,
            route_key,
            decision,
            policy.as_ref(),
            age,
            observed_at_ms,
        ));
    }
}

/// The route's two swap instructions from the snapshot that priced it. Leg 1
/// must return at least the quoted base; leg 2 must return `quote_in + min_profit`.
#[allow(clippy::too_many_arguments)]
fn exec_candidate(
    pair: &PairRuntime,
    hook: &ExecHook,
    route: &AtomicRoute,
    buy: &dyn PoolQuoter,
    sell: &dyn PoolQuoter,
    quoters: &[Box<dyn PoolQuoter>],
    route_key: &str,
    tip: u64,
    min_profit: u64,
) -> Result<ExecCandidate> {
    let trader = &hook.trader;
    let sell_minimum = route
        .quote_in
        .checked_add(min_profit)
        .context("minimum sell output overflows")?;
    Ok(ExecCandidate {
        pair: pair.config.name.clone(),
        route_key: route_key.to_owned(),
        buy_venue: buy.venue().to_owned(),
        sell_venue: sell.venue().to_owned(),
        trader: *trader,
        legs: vec![
            buy.swap_instruction(trader, false, route.quote_in, route.base_amount)?,
            sell.swap_instruction(trader, true, route.base_amount, sell_minimum)?,
        ],
        quote_in: route.quote_in,
        guard_extra: 0,
        base_amount: route.base_amount,
        expected_quote_out: route.quote_out,
        min_profit,
        tip_lamports: quote_to_lamports(tip, &pair.pair, quoters)
            .context("tip cannot be converted to lamports for this pair")?,
        observed_slot: buy.observed_slot().min(sell.observed_slot()),
        lookup_tables: hook.lookup_tables.clone(),
    })
}

fn publish_strategy(
    pair: &PairRuntime,
    quoters: &[Box<dyn PoolQuoter>],
    best: Option<&AtomicRoute>,
    radar: &Radar,
    observed_at_ms: u64,
    streamed: bool,
) {
    let usdc = Pubkey::from_str(USDC).expect("constant USDC mint");
    let edge_bps = best.map(|route| route.gross_edge as f64 / route.quote_in as f64 * 10_000.0);
    let capacity_usd = best
        .filter(|_| pair.pair.quote_mint == usdc)
        .map(|route| route.quote_in as f64 / 10_f64.powi(i32::from(pair.pair.quote_decimals)));
    radar.set_strategy(crate::strategy::StrategySnapshot {
        id: format!("atomic:{}", pair.config.name),
        name: format!("Solana atomic pool↔pool {}", pair.config.name),
        kind: crate::strategy::StrategyKind::Arbitrage,
        apy_pct: None,
        edge_bps,
        capacity_usd,
        status: if best.is_some() { "route above zero gross edge".to_owned() } else { "no route: pools inside each other's fees".to_owned() },
        inputs: json!({
            "pools": quoters.iter().map(|q| format!("{}:{}", q.venue(), q.pool_address())).collect::<Vec<_>>(),
            "best_route": best.map(|route| json!({
                "buy": quoters[route.buy_index].pool_address(),
                "sell": quoters[route.sell_index].pool_address(),
                "quote_in_raw": route.quote_in,
                "gross_edge_raw": route.gross_edge.to_string(),
            })),
        }),
        risks: vec![
            if streamed {
                "state streams over Yellowstone gRPC; latency is bounded by the provider and region".to_owned()
            } else {
                "state is polled over HTTP (~400 ms per tick on a public RPC); streaming competitors see changes first".to_owned()
            },
            "edge is gross; the submit policy still deducts fee, tip and margin".to_owned(),
        ],
        updated_at_unix_ms: observed_at_ms,
    });
}

fn amount(raw: u64, decimals: u8) -> String {
    (Decimal::from(raw) / Decimal::from(10_u64.pow(decimals.into())))
        .normalize()
        .to_string()
}

fn signed_amount(raw: i128, decimals: u8) -> String {
    (Decimal::from_i128_with_scale(raw, 0) / Decimal::from(10_u64.pow(decimals.into())))
        .normalize()
        .to_string()
}

fn signal(
    pair: &PairRuntime,
    route: &AtomicRoute,
    buy: &dyn PoolQuoter,
    sell: &dyn PoolQuoter,
    quoters: &[Box<dyn PoolQuoter>],
    route_key: String,
    decision: Option<Decision>,
    policy: Option<&SubmitPolicy>,
    state_age_slots: u64,
    observed_at_ms: u64,
) -> Signal {
    let quote_decimals = pair.pair.quote_decimals;
    let gross_bps = (Decimal::from_i128_with_scale(route.gross_edge, 0)
        / Decimal::from(route.quote_in)
        * Decimal::from(10_000))
    .round_dp(2);
    // Calculate the policy tip for every observation, including skipped ones,
    // so a known negative net remains visible to agents.
    let policy_tip_quote = match (&decision, policy) {
        (Some(Decision::Submit { tip, .. }), _) => Some(*tip),
        (_, Some(policy)) => u64::try_from(route.gross_edge)
            .ok()
            .map(|gross| policy.tip_for_gross(gross)),
        _ => None,
    };
    let policy_tip_lamports =
        policy_tip_quote.and_then(|tip| quote_to_lamports(tip, &pair.pair, quoters));
    let relay_tip_quote = |minimum_tip_lamports: u64| {
        lamports_to_quote(
            policy_tip_lamports?.max(minimum_tip_lamports),
            &pair.pair,
            quoters,
        )
    };
    let jito_tip_quote = relay_tip_quote(crate::sol_exec::JITO_MIN_TIP_LAMPORTS);
    let sender_tip_quote = relay_tip_quote(crate::sol_exec::SENDER_MIN_TIP_LAMPORTS);
    let net_after_relay = |tip_quote: Option<u64>| {
        policy
            .zip(tip_quote)
            .and_then(|(policy, tip)| net_after_modeled_costs(route.gross_edge, policy.tx_fee, tip))
    };
    let jito_net = net_after_relay(jito_tip_quote);
    let sender_net = net_after_relay(sender_tip_quote);
    let net = sender_net.map(|net| signed_amount(net, quote_decimals));
    let (status, decision_detail) = match &decision {
        Some(Decision::Submit {
            tip,
            min_profit,
            expected_net,
        }) => (
            "candidate_clears_modeled_fee_tip_margin".to_owned(),
            json!({
                "decision": "simulate_candidate",
                "tip_quote": amount(*tip, quote_decimals),
                "on_chain_min_profit_quote": amount(*min_profit, quote_decimals),
                "jito_tip_quote": jito_tip_quote.map(|tip| amount(tip, quote_decimals)),
                "sender_tip_quote": sender_tip_quote.map(|tip| amount(tip, quote_decimals)),
                "policy_expected_net_quote": amount(*expected_net, quote_decimals),
                "estimated_net_after_jito_costs_quote": jito_net.map(|net| signed_amount(net, quote_decimals)),
                "estimated_net_after_sender_costs_quote": sender_net.map(|net| signed_amount(net, quote_decimals)),
            }),
        ),
        Some(Decision::Skip(reason)) => (
            format!("skip_{reason:?}").to_lowercase(),
            json!({
                "decision": "skip",
                "reason": format!("{reason:?}"),
                "jito_tip_quote": jito_tip_quote.map(|tip| amount(tip, quote_decimals)),
                "sender_tip_quote": sender_tip_quote.map(|tip| amount(tip, quote_decimals)),
                "estimated_net_after_jito_costs_quote": jito_net.map(|net| signed_amount(net, quote_decimals)),
                "estimated_net_after_sender_costs_quote": sender_net.map(|net| signed_amount(net, quote_decimals)),
            }),
        ),
        None => (
            "indicative_costs_not_convertible_to_quote".to_owned(),
            json!({"decision": "unknown_costs"}),
        ),
    };
    Signal {
        observed_at_unix_ms: observed_at_ms,
        lane: LANE.to_owned(),
        market: pair.config.name.clone(),
        route_key,
        buy_venue: format!("{}:{}", buy.venue(), short(&buy.pool_address())),
        sell_venue: format!("{}:{}", sell.venue(), short(&sell.pool_address())),
        settlement: Settlement::Atomic,
        base_size: amount(route.base_amount, pair.pair.base_decimals),
        quote_symbol: pair
            .config
            .name
            .rsplit('_')
            .next()
            .unwrap_or_default()
            .to_owned(),
        buy_cost_quote: amount(route.quote_in, quote_decimals),
        sell_proceeds_quote: amount(route.quote_out, quote_decimals),
        gross_edge_quote: amount(u64::try_from(route.gross_edge).unwrap_or(0), quote_decimals),
        gross_edge_bps: gross_bps.normalize().to_string(),
        net_edge_quote: net,
        status,
        max_data_age_ms: None,
        agent_assessment: None,
        detail: json!({
            "buy_pool": buy.pool_address(),
            "sell_pool": sell.pool_address(),
            "buy_slot": buy.observed_slot(),
            "sell_slot": sell.observed_slot(),
            "state_age_slots": state_age_slots,
            "quote_in_raw": route.quote_in,
            "base_amount_raw": route.base_amount,
            "quote_out_raw": route.quote_out,
            "economics": {
                "gross_edge_definition": "sell quote out minus buy quote in; pool swap fees are included in exact-input pool quotes",
                "transaction_fee_quote": policy.map(|policy| amount(policy.tx_fee, quote_decimals)),
                "safety_margin_quote": policy.map(|policy| amount(policy.safety_margin, quote_decimals)),
                "safety_margin_is_cost": false,
                "net_edge_definition": "gross edge minus configured transaction fee and the conservative Helius Sender dual-route tip estimate; safety margin is a hurdle, not a direct fee",
                "reported_net_relay": "helius_sender_dual_route",
                "helius_sender_min_tip_lamports": crate::sol_exec::SENDER_MIN_TIP_LAMPORTS,
                "jito_min_tip_lamports": crate::sol_exec::JITO_MIN_TIP_LAMPORTS,
            },
            "submit": decision_detail,
        }),
    }
}

fn short(address: &str) -> String {
    if address.len() > 10 {
        format!("{}…{}", &address[..4], &address[address.len() - 4..])
    } else {
        address.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::atomic::tests::TestCpPool;

    fn cp(base: u64, quote: u64) -> Box<dyn PoolQuoter> {
        Box::new(TestCpPool {
            base_reserve: base,
            quote_reserve: quote,
            fee_ppm: 2_500,
        })
    }

    fn pair(base: &str, quote: &str) -> Pair {
        Pair {
            base_mint: Pubkey::from_str(base).unwrap(),
            quote_mint: Pubkey::from_str(quote).unwrap(),
            base_decimals: 9,
            quote_decimals: 6,
        }
    }

    #[test]
    fn debounce_coalesces_updates_from_the_first_receipt_without_postponing() {
        let window = Duration::from_millis(20);
        let mut debouncer = Debouncer::new(window);
        let t0 = Instant::now();
        assert_eq!(debouncer.next_deadline(), None);
        debouncer.mark(0, t0);
        debouncer.mark(0, t0 + Duration::from_millis(15));
        debouncer.mark(0, t0 + Duration::from_millis(19));
        assert_eq!(
            debouncer.next_deadline(),
            Some(t0 + window),
            "later updates join the window, they do not extend it"
        );
        assert!(debouncer
            .take_due(t0 + Duration::from_millis(19))
            .is_empty());
        let due = debouncer.take_due(t0 + window);
        let expected = Pending {
            first_received_at: t0,
            updates: 3,
        };
        assert_eq!(due, vec![(0, expected)]);
        assert_eq!(debouncer.next_deadline(), None, "fired pairs are cleared");
        debouncer.mark(0, t0 + Duration::from_millis(25));
        assert_eq!(
            debouncer.next_deadline(),
            Some(t0 + Duration::from_millis(45)),
            "an update after firing opens a new window"
        );
    }

    #[test]
    fn debounce_tracks_pairs_independently_and_fires_overdue_ones_at_once() {
        let mut debouncer = Debouncer::new(Duration::from_millis(20));
        let t0 = Instant::now();
        debouncer.mark(1, t0 + Duration::from_millis(5));
        debouncer.mark(0, t0);
        debouncer.mark(2, t0 + Duration::from_millis(30));
        // A busy lane checks late: both overdue pairs fire, earliest first.
        let due = debouncer.take_due(t0 + Duration::from_millis(40));
        let fired: Vec<usize> = due.iter().map(|(pair, _)| *pair).collect();
        assert_eq!(fired, vec![0, 1]);
        assert_eq!(
            debouncer.next_deadline(),
            Some(t0 + Duration::from_millis(50))
        );
    }

    #[test]
    fn pair_deps_ignore_the_clock_and_follow_the_latest_scan() {
        let (a, b, c) = (
            Pubkey::new_unique(),
            Pubkey::new_unique(),
            Pubkey::new_unique(),
        );
        let clock = solana_sdk::sysvar::clock::ID;
        let reads = |keys: &[Pubkey]| -> crate::meteora::ReadSet {
            Arc::new(std::sync::Mutex::new(keys.to_vec()))
        };
        let mut deps = PairDeps::new(2);
        deps.update(0, &reads(&[a, b, clock]), true);
        deps.update(1, &reads(&[b]), true);
        assert_eq!(deps.pairs_reading(&a), vec![0]);
        assert_eq!(deps.pairs_reading(&b), vec![0, 1]);
        assert!(deps.pairs_reading(&clock).is_empty());
        deps.update(0, &reads(&[c]), true);
        assert!(
            deps.pairs_reading(&a).is_empty(),
            "a successful scan replaces the set"
        );
        assert_eq!(deps.pairs_reading(&b), vec![1]);
        deps.update(0, &reads(&[a]), false);
        assert_eq!(
            deps.pairs_reading(&c),
            vec![0],
            "a failed scan only adds keys"
        );
        assert_eq!(deps.pairs_reading(&a), vec![0]);
    }

    #[test]
    fn lamport_costs_convert_through_the_pairs_own_price() {
        // 1 SOL sells for ~150 USDC in this pool → 10,000 lamports ≈ 1,496 raw USDC (0.0015).
        let pools = vec![cp(1_000_000_000_000, 150_000_000_000)];
        let sol_usdc = pair(WSOL, USDC);
        let converted = lamports_to_quote(10_000, &sol_usdc, &pools).unwrap();
        assert!((1_480..=1_500).contains(&converted), "got {converted}");
        assert!(lamports_to_quote(1, &sol_usdc, &pools).unwrap() > 0);
        let sender_floor_quote =
            lamports_to_quote(crate::sol_exec::SENDER_MIN_TIP_LAMPORTS, &sol_usdc, &pools).unwrap();
        assert!(
            quote_to_lamports(sender_floor_quote, &sol_usdc, &pools).unwrap()
                >= crate::sol_exec::SENDER_MIN_TIP_LAMPORTS,
            "quote conversion must not round the Sender floor below the relay minimum"
        );
    }

    #[test]
    fn net_after_modeled_costs_preserves_known_losses() {
        assert_eq!(net_after_modeled_costs(100, 60, 41), Some(-1));
        assert_eq!(net_after_modeled_costs(100, 60, 40), Some(0));
        assert_eq!(net_after_modeled_costs(100, 60, 39), Some(1));
        assert_eq!(
            crate::sol_exec::SENDER_MIN_TIP_LAMPORTS,
            1_000_000,
            "the generated Sender payload uses dual-route defaults"
        );
    }

    #[test]
    fn wsol_quote_needs_no_conversion_and_unrelated_pairs_are_unknown() {
        let memecoin = Pubkey::new_unique().to_string();
        assert_eq!(
            lamports_to_quote(10_000, &pair(&memecoin, WSOL), &[]),
            Some(10_000)
        );
        assert_eq!(
            lamports_to_quote(10_000, &pair(&memecoin, USDC), &[]),
            None,
            "no SOL leg to price costs"
        );
        assert_eq!(lamports_to_quote(0, &pair(&memecoin, USDC), &[]), Some(0));
    }
}
