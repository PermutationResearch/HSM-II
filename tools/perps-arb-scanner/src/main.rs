mod access;
mod api;
mod atomic;
mod backpack;
mod config;
mod evm;
mod gateway;
mod hl_mm;
mod lending;
mod lst_carry;
mod lst_exec;
mod lst_loop;
mod lst_venues;
mod lst_wallet;
mod meteora;
mod orca_whirlpool;
mod paper;
mod phoenix_history;
mod pool_health;
mod pump_amm;
mod questdb;
mod radar;
mod raydium_clmm;
mod raydium_cpmm;
mod replay;
mod report;
mod rh_exec;
mod rh_ingest;
mod scanner;
mod server;
mod sizing;
mod sol_dry_run;
mod sol_exec;
mod solana_atomic;
mod solana_venues;
mod stake_pools;
mod stocks;
mod strategy;
mod verify;
mod wal;
mod ws_client;
mod yellowstone;

use anyhow::{bail, ensure, Context, Result};
use backpack::{parse_depth_update, parse_ws_text, subscribe_depth, BookCell};
use clap::{Parser, Subcommand, ValueEnum};
use config::{AppConfig, MarketConfig, PoolConfig};
use futures_util::{SinkExt, StreamExt};
use meteora::{DlmmPoolState, RpcClient};
use radar::Radar;
use serde_json::Value;
use std::{
    collections::HashMap,
    net::SocketAddr,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};
use tokio::{
    sync::{mpsc, RwLock},
    task::JoinSet,
};
use tokio_tungstenite::tungstenite::Message;

#[derive(Debug, Parser)]
#[command(
    name = "perps-arb-scanner",
    about = "Read-only arbitrage radar: Backpack ↔ Meteora DLMM, and Robinhood Chain stock tokens"
)]
struct Args {
    #[command(subcommand)]
    command: Option<Command>,
    #[command(flatten)]
    run: RunArgs,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Create an API key: prints the token once and the keys-file entry (hash only).
    ApiKey {
        #[arg(long)]
        id: String,
        #[arg(long, value_delimiter = ',', default_value = "read,stream,mcp")]
        scopes: Vec<api::Scope>,
        #[arg(long, default_value_t = 600)]
        requests_per_minute: u32,
    },
    /// Print the two transactions that pay data revenue into AccessStaking: the
    /// revenue-token approval and `notifyRevenue`. Nothing is signed or sent; the
    /// treasury multisig submits them.
    RevenueCalldata {
        /// AccessStaking contract.
        #[arg(long)]
        staking: String,
        /// Revenue token (for example USDG).
        #[arg(long)]
        revenue_token: String,
        /// Amount in whole tokens, e.g. 1250.50.
        #[arg(long)]
        amount: String,
        #[arg(long, default_value_t = 6)]
        decimals: u32,
    },
    /// Simulate an SPL LST's premium (deposit SOL -> sell LST) and discount (buy LST
    /// -> instant WithdrawSol) routes on every DEX pool, keyless, against our quotes.
    VerifyLstRoute {
        #[arg(long)]
        lst: String,
        /// Route size in SOL.
        #[arg(long, default_value_t = 1.0)]
        sol: f64,
        /// Any wallet holding more than `sol` SOL; used only as a public key.
        #[arg(long)]
        simulate_as: String,
    },
    /// Compare our exact-input quotes with Jupiter's for the same pool and amount.
    VerifyQuotes {
        #[arg(long, value_enum)]
        venue: solana_venues::SolVenue,
        #[arg(long)]
        base_mint: String,
        #[arg(long, default_value = "So11111111111111111111111111111111111111112")]
        quote_mint: String,
        #[arg(long)]
        base_decimals: u8,
        #[arg(long, default_value_t = 9)]
        quote_decimals: u8,
        /// Raw base amounts to sell.
        #[arg(long, value_delimiter = ',')]
        base_in: Vec<u64>,
        /// Raw quote amounts to spend.
        #[arg(long, value_delimiter = ',')]
        quote_in: Vec<u64>,
        #[arg(long, default_value = "https://lite-api.jup.ag/swap/v1/quote")]
        jupiter_url: String,
        /// Also build the real swap instructions and simulate, per `--quote-in`, the buy
        /// and the matching sell as this wallet (signature checks off; nothing is signed
        /// or sent), comparing the program's payouts with our quotes. The sell needs a
        /// wallet that already holds the base.
        #[arg(long)]
        simulate_as: Option<String>,
    },
    /// Re-run a recorded solana-atomic WAL through the same loaders and route finder.
    Replay {
        #[arg(long)]
        wal_dir: PathBuf,
        /// Also write replayed signals to this directory.
        #[arg(long)]
        record_dir: Option<PathBuf>,
        /// Exit non-zero unless every tick's quote digest matches the live run.
        #[arg(long)]
        verify: bool,
    },
    /// Summarize recorded signals from a signals-*.jsonl file or a directory of them.
    Report {
        path: PathBuf,
        /// Override the per-lane episode gap (5 s Solana, 45 s stocks).
        #[arg(long)]
        episode_gap_ms: Option<u64>,
    },
}

#[derive(Debug, clap::Args)]
struct RunArgs {
    #[arg(long)]
    config: Option<PathBuf>,
    /// Comma-separated lanes to run. Defaults to the deploy bundle's read-only radar lanes.
    #[arg(
        long,
        value_delimiter = ',',
        default_value = "lst-carry,stocks,solana-atomic,solana"
    )]
    lanes: Vec<Lane>,
    /// Serve the dashboard and JSON API on this address, e.g. 127.0.0.1:8787.
    #[arg(long)]
    listen: Option<SocketAddr>,
    /// API keys file (TOML, hashes only). Required to --listen on a non-loopback
    /// address; with it every data route needs a scoped bearer key.
    #[arg(long)]
    api_keys: Option<PathBuf>,
    /// Append every signal to signals-YYYY-MM-DD.jsonl in this directory.
    #[arg(long)]
    record_dir: Option<PathBuf>,
    /// Do not print signals as JSON lines on stdout.
    #[arg(long)]
    quiet: bool,
    /// Sequence and append raw inputs (solana-atomic account reads, ticks) to a WAL here.
    #[arg(long)]
    wal_dir: Option<PathBuf>,
    #[arg(long, default_value_t = 256)]
    wal_max_file_mb: u64,
    /// Stream signals and WAL events to QuestDB over ILP/HTTP, e.g. http://127.0.0.1:9000.
    #[arg(long)]
    questdb_url: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum Lane {
    Solana,
    Stocks,
    /// Atomic pool↔pool routes across Solana venues.
    SolanaAtomic,
    /// Hyperliquid paper market maker (simulated fills, no orders sent).
    HlMm,
    /// LST strategies: delta-neutral carry, premium (atomic) and discount (unstake).
    LstCarry,
}

enum FeedEvent {
    Connected,
    Disconnected,
    Message(Value),
    Heartbeat,
}

type PoolCell = Arc<RwLock<Option<Arc<DlmmPoolState>>>>;

const HISTORY_CAPACITY: usize = 10_000;

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    if let Some(Command::ApiKey {
        id,
        scopes,
        requests_per_minute,
    }) = &args.command
    {
        let (token, entry) = api::new_key(id, scopes, *requests_per_minute)?;
        eprintln!("API key token for {id} (shown once; store it in the client's secret manager):");
        println!("{token}");
        eprintln!("\nAppend this entry to the --api-keys file:\n\n{entry}");
        return Ok(());
    }
    if let Some(Command::VerifyLstRoute {
        lst,
        sol,
        simulate_as,
    }) = &args.command
    {
        let lst_config = match &args.run.config {
            Some(path) => AppConfig::load(path)?.lst_carry.unwrap_or_default(),
            None => lst_carry::LstCarryConfig::default(),
        };
        let report = lst_exec::verify(&lst_config, lst, *sol, simulate_as).await?;
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }
    if let Some(Command::RevenueCalldata {
        staking,
        revenue_token,
        amount,
        decimals,
    }) = &args.command
    {
        println!(
            "{}",
            access::revenue_calldata(staking, revenue_token, amount, *decimals)?
        );
        return Ok(());
    }
    if let Some(Command::VerifyQuotes {
        venue,
        base_mint,
        quote_mint,
        base_decimals,
        quote_decimals,
        base_in,
        quote_in,
        jupiter_url,
        simulate_as,
    }) = &args.command
    {
        let rpc = RpcClient::new(AppConfig::default().solana.rpc_url)?;
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .build()?;
        let plans = base_in
            .iter()
            .map(|a| (true, *a))
            .chain(quote_in.iter().map(|a| (false, *a)));
        for (base_to_quote, amount_in) in plans {
            let request = verify::Request {
                venue: *venue,
                pair: solana_venues::Pair {
                    base_mint: base_mint.parse()?,
                    quote_mint: quote_mint.parse()?,
                    base_decimals: *base_decimals,
                    quote_decimals: *quote_decimals,
                },
                base_to_quote,
                amount_in,
                jupiter_url: jupiter_url.clone(),
            };
            match verify::compare(&rpc, &http, &request).await {
                Ok(comparison) => {
                    println!("{}", serde_json::to_string(&comparison)?);
                    if let (Some(owner), false) = (simulate_as, base_to_quote) {
                        let pool = comparison.pool.parse()?;
                        let quoter =
                            solana_venues::load_pool(&rpc, *venue, pool, &request.pair).await?;
                        let trader =
                            verify::trader_for(&rpc, owner.parse()?, &request.pair).await?;
                        match verify::probe_swaps(&rpc, &http, quoter.as_ref(), &trader, amount_in)
                            .await
                        {
                            Ok(probe) => println!("{}", serde_json::to_string(&probe)?),
                            Err(error) => eprintln!("{venue:?} {amount_in} simulation: {error:#}"),
                        }
                    }
                }
                Err(error) => eprintln!("{venue:?} {amount_in}: {error:#}"),
            }
        }
        return Ok(());
    }
    if let Some(Command::Replay {
        wal_dir,
        record_dir,
        verify,
    }) = &args.command
    {
        let radar = Radar::new(HISTORY_CAPACITY, record_dir.clone(), false);
        let summary = replay::replay_atomic(wal_dir, radar).await?;
        println!("{}", serde_json::to_string_pretty(&summary)?);
        ensure!(
            !verify || (summary.digest_mismatches == 0 && summary.ticks > 0),
            "replay verification failed: {} of {} ticks diverged",
            summary.digest_mismatches,
            summary.ticks
        );
        return Ok(());
    }
    if let Some(Command::Report {
        path,
        episode_gap_ms,
    }) = args.command
    {
        let (signals, unreadable) = report::load(&path)?;
        let mut summary = report::summarize(&signals, episode_gap_ms);
        summary.unreadable_lines = unreadable;
        println!("{}", serde_json::to_string_pretty(&summary)?);
        return Ok(());
    }
    let run = args.run;
    ensure!(!run.lanes.is_empty(), "select at least one lane");
    let config = if let Some(path) = &run.config {
        AppConfig::load(path)?
    } else {
        let default_path = PathBuf::from("tools/perps-arb-scanner/config.toml");
        if default_path.exists() {
            AppConfig::load(&default_path)?
        } else {
            eprintln!("no config.toml found; using built-in read-only defaults");
            AppConfig::default()
        }
    };
    let radar = Radar::new(HISTORY_CAPACITY, run.record_dir.clone(), !run.quiet);
    let stocks_config = config.stocks.clone().unwrap_or_default();
    let atomic_config = config.solana_atomic.clone().unwrap_or_default();
    let mm_config = config.hl_mm.clone().unwrap_or_default();
    let lst_config = config.lst_carry.clone().unwrap_or_default();
    let access_config = config.access.clone();
    let gateway_config = config.gateway.clone();
    let (event_sink, event_source) = if run.questdb_url.is_some() {
        let (sender, receiver) = std::sync::mpsc::sync_channel(10_000);
        (Some(sender), Some(receiver))
    } else {
        (None, None)
    };
    let sequencer = match &run.wal_dir {
        Some(dir) => Some(wal::Sequencer::start(
            dir,
            run.wal_max_file_mb * 1024 * 1024,
            65_536,
            event_sink,
        )?),
        None => None,
    };
    let (mm_lines, mm_line_source) = if run.questdb_url.is_some() {
        let (sender, receiver) = tokio::sync::mpsc::channel(10_000);
        (Some(sender), Some(receiver))
    } else {
        (None, None)
    };
    let mut tasks = JoinSet::new();
    if let Some(sequencer) = sequencer.clone() {
        tasks.spawn(report_wal_health(sequencer, radar.clone()));
    }
    if let Some(url) = &run.questdb_url {
        tasks.spawn(questdb::run(
            url.clone(),
            radar.clone(),
            event_source,
            mm_line_source,
        ));
    }
    if run.lanes.contains(&Lane::Solana) {
        tasks.spawn(run_solana_lane(config, radar.clone()));
    }
    if run.lanes.contains(&Lane::LstCarry) {
        tasks.spawn(lst_carry::run(lst_config.clone(), radar.clone()));
    }
    if run.lanes.contains(&Lane::HlMm) {
        tasks.spawn(hl_mm::run(mm_config, radar.clone(), mm_lines.clone()));
    }
    if run.lanes.contains(&Lane::SolanaAtomic) {
        tasks.spawn(solana_atomic::run(
            atomic_config,
            radar.clone(),
            sequencer.clone(),
            mm_lines.clone(),
        ));
    }
    if run.lanes.contains(&Lane::Stocks) {
        tasks.spawn(stocks::run(
            stocks_config,
            radar.clone(),
            sequencer.clone(),
            mm_lines.clone(),
        ));
    }
    if let Some(addr) = run.listen {
        let access = match &access_config {
            Some(access) => Some(access::Access::new(
                access.clone(),
                access::rpc_stake_reader(access)?,
            )?),
            None => None,
        };
        let auth = if run.api_keys.is_some() || access.is_some() {
            Some(api::Auth::new(run.api_keys.as_deref(), access)?)
        } else {
            None
        };
        let upstream = match &gateway_config {
            Some(gateway) => Some(Arc::new(gateway::Upstream::new(gateway)?)),
            None => None,
        };
        let lst_builder = Some(Arc::new(lst_wallet::Builder::new(lst_config)?));
        tasks.spawn(server::serve_with_builder(
            radar.clone(),
            addr,
            auth,
            upstream,
            lst_builder,
        ));
    }
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {
            eprintln!("shutdown requested");
            Ok(())
        }
        Some(finished) = tasks.join_next() => {
            finished.context("lane task panicked")??;
            bail!("a lane or the HTTP server stopped unexpectedly")
        }
    }
}

/// Publishes the WAL writer's counters as venue health for the dashboard.
async fn report_wal_health(sequencer: wal::Sequencer, radar: Arc<Radar>) -> Result<()> {
    loop {
        let dropped = sequencer.dropped();
        radar.set_health(
            "wal",
            dropped == 0 && !sequencer.failed(),
            format!(
                "{} events written, {dropped} dropped, writer_failed={}",
                sequencer.written(),
                sequencer.failed()
            ),
        );
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

/// Backpack depth vs allowlisted Meteora DLMM pools. Every route here is a
/// prefunded two-leg route: the CEX and Solana legs never settle atomically.
async fn run_solana_lane(mut loaded_config: AppConfig, radar: Arc<Radar>) -> Result<()> {
    discover_missing_pools(&mut loaded_config).await?;
    loaded_config.validate()?;
    if loaded_config.backpack.taker_fee_bps.is_none() {
        eprintln!("Backpack taker fee is unknown; candidates will show break-even fee data, not net profit");
    }
    let config = Arc::new(loaded_config);
    let symbols: Vec<String> = config
        .markets
        .iter()
        .map(|market| market.symbol.clone())
        .collect();
    let market_by_symbol: HashMap<String, MarketConfig> = config
        .markets
        .iter()
        .cloned()
        .map(|market| (market.symbol.to_ascii_uppercase(), market))
        .collect();
    let book_cells: HashMap<String, BookCell> = config
        .markets
        .iter()
        .map(|market| (market.symbol.to_ascii_uppercase(), BookCell::default()))
        .collect();
    let connected = Arc::new(AtomicBool::new(false));
    let (feed_tx, mut feed_rx) = mpsc::channel(16_384);
    tokio::spawn(backpack_feed_loop(
        config.backpack.ws_url.clone(),
        symbols,
        feed_tx,
    ));

    let pool_cells = start_pool_refreshers(&config)?;
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()?;
    let resync_busy: HashMap<String, Arc<AtomicBool>> = book_cells
        .keys()
        .map(|symbol| (symbol.clone(), Arc::new(AtomicBool::new(false))))
        .collect();
    let mut last_emitted = HashMap::<String, String>::new();
    let mut last_stale_log = HashMap::<String, Instant>::new();
    let mut last_health = HashMap::<String, Instant>::new();
    let mut scan_tick =
        tokio::time::interval(Duration::from_millis(config.scanner.scan_interval_ms));

    eprintln!(
        "scanner started in read-only mode; configured markets: {}",
        config.markets.len()
    );
    loop {
        tokio::select! {
            event = feed_rx.recv() => {
                match event {
                    Some(FeedEvent::Connected) => {
                        connected.store(true, Ordering::Release);
                        radar.set_health("backpack", true, "depth stream connected");
                        eprintln!("Backpack depth stream connected; synchronizing REST snapshots");
                        for market in &config.markets {
                            let key = market.symbol.to_ascii_uppercase();
                            if let Some(cell) = book_cells.get(&key) {
                                cell.invalidate().await;
                                schedule_book_snapshot(
                                    http.clone(), config.clone(), market.clone(), cell.clone(),
                                    resync_busy[&key].clone(), connected.clone(),
                                );
                            }
                        }
                    }
                    Some(FeedEvent::Disconnected) => {
                        connected.store(false, Ordering::Release);
                        radar.set_health("backpack", false, "depth stream disconnected");
                        eprintln!("Backpack depth stream disconnected; invalidating local books");
                        for cell in book_cells.values() {
                            cell.invalidate().await;
                        }
                    }
                    Some(FeedEvent::Heartbeat) => {
                        for cell in book_cells.values() {
                            cell.touch().await;
                        }
                    }
                    Some(FeedEvent::Message(value)) => {
                        let stream_symbol = value.get("stream").and_then(Value::as_str)
                            .and_then(|stream| stream.strip_prefix("depth."));
                        let parsed = market_for_message(&value, stream_symbol, &market_by_symbol);
                        let Some((key, market)) = parsed else {
                            continue;
                        };
                        let cell = &book_cells[&key];
                        match parse_depth_update(&value, market.base_decimals) {
                            Ok((_, update)) => {
                                if let Err(error) = cell.apply_update(
                                    update,
                                    Duration::from_millis(config.scanner.event_max_age_ms),
                                ).await {
                                    eprintln!("{} book invalidated: {error:#}", market.symbol);
                                    schedule_book_snapshot(
                                        http.clone(), config.clone(), market.clone(), cell.clone(),
                                        resync_busy[&key].clone(), connected.clone(),
                                    );
                                }
                            }
                            Err(error) => {
                                eprintln!("{} depth message rejected: {error:#}", market.symbol);
                                cell.invalidate().await;
                                schedule_book_snapshot(
                                    http.clone(), config.clone(), market.clone(), cell.clone(),
                                    resync_busy[&key].clone(), connected.clone(),
                                );
                            }
                        }
                    }
                    None => bail!("Backpack feed task ended"),
                }
            }
            _ = scan_tick.tick() => {
                if !connected.load(Ordering::Acquire) {
                    continue;
                }
                for market in &config.markets {
                    let key = market.symbol.to_ascii_uppercase();
                    let cell = &book_cells[&key];
                    let Some(book) = cell.book().await else {
                        continue;
                    };
                    if !book.is_fresh(Duration::from_millis(config.scanner.book_max_age_ms)) {
                        cell.invalidate().await;
                        schedule_book_snapshot(
                            http.clone(), config.clone(), market.clone(), cell.clone(),
                            resync_busy[&key].clone(), connected.clone(),
                        );
                        continue;
                    }
                    let mut current_pools = Vec::new();
                    for (pool_address, state_cell) in &pool_cells[&key] {
                        if let Some(pool) = state_cell.read().await.as_ref() {
                            if pool.observed_at.elapsed() <= Duration::from_millis(config.solana.state_max_age_ms) {
                                current_pools.push(pool.clone());
                            } else {
                                let stale_key = format!("{key}:{pool_address}");
                                let should_log = last_stale_log
                                    .get(&stale_key)
                                    .is_none_or(|last| last.elapsed() >= Duration::from_secs(30));
                                if should_log {
                                    eprintln!("{} Meteora pool {} state is stale", market.symbol, pool_address);
                                    last_stale_log.insert(stale_key, Instant::now());
                                }
                            }
                        }
                    }
                    let pool_total = pool_cells[&key].len();
                    let health_key = format!("meteora {}", market.symbol);
                    if last_health.get(&health_key).is_none_or(|at: &Instant| at.elapsed() >= Duration::from_secs(1)) {
                        radar.set_health(
                            &health_key,
                            !current_pools.is_empty(),
                            format!("{}/{} pools fresh", current_pools.len(), pool_total),
                        );
                        last_health.insert(health_key, Instant::now());
                    }
                    if current_pools.is_empty() {
                        continue;
                    }
                    match scanner::scan_market(&config, market, &book, &current_pools) {
                        Ok(opportunities) => {
                            for opportunity in opportunities {
                                if last_emitted.get(&opportunity.candidate_key) == Some(&opportunity.fingerprint) {
                                    continue;
                                }
                                last_emitted.insert(opportunity.candidate_key.clone(), opportunity.fingerprint.clone());
                                match opportunity.to_signal(&market.quote_symbol) {
                                    Ok(signal) => radar.publish(signal),
                                    Err(error) => eprintln!("{} signal conversion failed: {error:#}", market.symbol),
                                }
                            }
                        }
                        Err(error) => eprintln!("{} candidate evaluation failed: {error:#}", market.symbol),
                    }
                }
            }
        }
    }
}

async fn discover_missing_pools(config: &mut AppConfig) -> Result<()> {
    let rpc = RpcClient::new(config.solana.rpc_url.clone())?;
    for market in &mut config.markets {
        if !market.pools.is_empty() {
            continue;
        }
        eprintln!(
            "discovering Meteora DLMM pools for {} on Solana",
            market.symbol
        );
        let discovered = rpc
            .discover_dlmm_pools(&market.base_mint, &market.quote_mint)
            .await
            .with_context(|| format!("discovering Meteora pools for {}", market.symbol))?;
        let discovered_count = discovered.len();
        let addresses: Vec<_> = discovered
            .into_iter()
            .take(config.solana.max_auto_discovered_pools.into())
            .collect();
        ensure!(
            !addresses.is_empty(),
            "no enabled, two-sided Meteora DLMM pools found for {} ({}/{})",
            market.symbol,
            market.base_mint,
            market.quote_mint
        );
        eprintln!(
            "selected {} of {} enabled DLMM pool(s) for {} by reserve depth",
            addresses.len(),
            discovered_count,
            market.symbol
        );
        market.pools = addresses
            .into_iter()
            .map(|address| PoolConfig { address })
            .collect();
    }
    Ok(())
}

fn market_for_message<'a>(
    value: &Value,
    stream_symbol: Option<&str>,
    markets: &'a HashMap<String, MarketConfig>,
) -> Option<(String, &'a MarketConfig)> {
    let symbol = value
        .get("data")
        .and_then(|data| data.get("symbol").or_else(|| data.get("s")))
        .and_then(Value::as_str)
        .or(stream_symbol)?;
    let key = symbol.to_ascii_uppercase();
    markets.get(&key).map(|market| (key, market))
}

fn schedule_book_snapshot(
    http: reqwest::Client,
    config: Arc<AppConfig>,
    market: MarketConfig,
    cell: BookCell,
    busy: Arc<AtomicBool>,
    connected: Arc<AtomicBool>,
) {
    if busy
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }
    tokio::spawn(async move {
        loop {
            if !connected.load(Ordering::Acquire) {
                break;
            }
            let result = backpack::fetch_snapshot(
                &http,
                &config.backpack.rest_url,
                &market.symbol,
                config.backpack.depth_limit,
            )
            .await;
            if let Ok(snapshot) = result {
                match cell
                    .install_snapshot(
                        &snapshot,
                        market.base_decimals,
                        Duration::from_millis(config.scanner.event_max_age_ms),
                    )
                    .await
                {
                    Ok(()) => break,
                    Err(error) => eprintln!(
                        "{} REST snapshot did not establish sequence continuity: {error:#}",
                        market.symbol
                    ),
                }
            } else if let Err(error) = result {
                eprintln!("{} REST depth snapshot failed: {error:#}", market.symbol);
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        busy.store(false, Ordering::Release);
    });
}

fn start_pool_refreshers(
    config: &Arc<AppConfig>,
) -> Result<HashMap<String, HashMap<String, PoolCell>>> {
    let rpc = RpcClient::new(config.solana.rpc_url.clone())?;
    let mut cells = HashMap::new();
    for market in &config.markets {
        let key = market.symbol.to_ascii_uppercase();
        let mut market_pools = HashMap::new();
        for pool in &market.pools {
            let cell = Arc::new(RwLock::new(None));
            market_pools.insert(pool.address.clone(), cell.clone());
            let rpc = rpc.clone();
            let pool_address = pool.address.clone();
            let base_mint = market.base_mint.clone();
            let quote_mint = market.quote_mint.clone();
            let base_decimals = market.base_decimals;
            let quote_decimals = market.quote_decimals;
            let interval = Duration::from_millis(config.solana.state_poll_ms);
            let bin_count = config.solana.bin_arrays_per_direction;
            tokio::spawn(async move {
                let mut consecutive_failures = 0_u32;
                loop {
                    match rpc
                        .load_dlmm_pool(
                            &pool_address,
                            &base_mint,
                            &quote_mint,
                            base_decimals,
                            quote_decimals,
                            bin_count,
                        )
                        .await
                    {
                        Ok(state) => {
                            *cell.write().await = Some(Arc::new(state));
                            consecutive_failures = 0;
                        }
                        Err(error) => {
                            consecutive_failures = consecutive_failures.saturating_add(1);
                            if consecutive_failures.is_power_of_two() {
                                eprintln!(
                                    "Meteora pool {pool_address} refresh failed ({consecutive_failures} consecutive): {error:#}"
                                );
                            }
                        }
                    }
                    let delay = if consecutive_failures == 0 {
                        interval
                    } else {
                        interval
                            .saturating_mul(1_u32 << consecutive_failures.min(5))
                            .min(Duration::from_secs(30))
                    };
                    tokio::time::sleep(delay).await;
                }
            });
        }
        cells.insert(key, market_pools);
    }
    Ok(cells)
}

async fn backpack_feed_loop(ws_url: String, symbols: Vec<String>, tx: mpsc::Sender<FeedEvent>) {
    let mut reconnect_delay = Duration::from_secs(1);
    loop {
        match subscribe_depth(&ws_url, &symbols).await {
            Ok(socket) => {
                reconnect_delay = Duration::from_secs(1);
                if tx.send(FeedEvent::Connected).await.is_err() {
                    return;
                }
                let (mut writer, mut reader) = socket.split();
                let mut heartbeat = tokio::time::interval(Duration::from_secs(5));
                heartbeat.tick().await;
                let disconnect_reason = loop {
                    tokio::select! {
                        _ = heartbeat.tick() => {
                            if let Err(error) = writer.send(Message::Ping(Vec::new())).await {
                                break format!("sending WebSocket ping: {error}");
                            }
                        }
                        incoming = reader.next() => {
                            match incoming {
                                Some(Ok(Message::Text(text))) => match parse_ws_text(&text) {
                                    Ok(Some(value)) => {
                                        if tx.send(FeedEvent::Message(value)).await.is_err() { return; }
                                    }
                                    Ok(None) => {
                                        if tx.send(FeedEvent::Heartbeat).await.is_err() { return; }
                                    }
                                    Err(error) => eprintln!("Backpack WebSocket payload ignored: {error:#}"),
                                },
                                Some(Ok(Message::Ping(payload))) => {
                                    if let Err(error) = writer.send(Message::Pong(payload)).await {
                                        break format!("replying to WebSocket ping: {error}");
                                    }
                                    if tx.send(FeedEvent::Heartbeat).await.is_err() { return; }
                                }
                                Some(Ok(Message::Pong(_))) => {
                                    if tx.send(FeedEvent::Heartbeat).await.is_err() { return; }
                                }
                                Some(Ok(Message::Close(frame))) => break format!("server closed WebSocket: {frame:?}"),
                                Some(Ok(_)) => {}
                                Some(Err(error)) => break format!("reading WebSocket: {error}"),
                                None => break "WebSocket stream ended".to_owned(),
                            }
                        }
                    }
                };
                eprintln!("Backpack WebSocket ended: {disconnect_reason}");
                let _ = tx.send(FeedEvent::Disconnected).await;
            }
            Err(error) => {
                eprintln!("Backpack WebSocket connect failed: {error:#}");
                let _ = tx.send(FeedEvent::Disconnected).await;
            }
        }
        tokio::time::sleep(reconnect_delay).await;
        reconnect_delay = (reconnect_delay * 2).min(Duration::from_secs(30));
    }
}
