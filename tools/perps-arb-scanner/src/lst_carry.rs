//! LST strategies on the unified board, all read-only:
//!
//! 1. Delta-neutral carry: hold an LST, short SOL-PERP (Hyperliquid or Backpack).
//!    Staking APY comes from the stake pool's own last-epoch vs current exchange
//!    rate, annualised with the *measured* epoch length (Clock + EpochSchedule),
//!    plus the annualised funding the short receives.
//! 2. Premium (atomic): SOL → `deposit_sol` into the pool at its exact rate → sell
//!    the LST on the best DEX pool, in one transaction. Only when the pool allows
//!    permissionless SOL deposits.
//! 3. Discount (wait): buy the LST on a DEX below redemption value, then unstake
//!    (withdrawal fee + deactivation until the epoch boundary).
//!
//! Stake pool layout: solana-program/stake-pool `program/src/state.rs` (Borsh,
//! parsed sequentially because Option/FutureEpoch fields shift later offsets).

use crate::{
    atomic::PoolQuoter,
    lst_venues::{self, RouteKind, Side as VenueSide, VenueBook, VenueRoute},
    meteora::RpcClient,
    radar::{now_unix_ms, Radar},
    solana_atomic::{AtomicPairConfig, PairRuntime},
    solana_venues::{load_pool, SolVenue, JUPITER_QUOTE_URL},
    strategy::{annualise_funding, DeltaNeutral, StrategyKind, StrategySnapshot},
};
use anyhow::{bail, ensure, Context, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use solana_sdk::{pubkey::Pubkey, sysvar};
use std::{str::FromStr, sync::Arc, time::Duration};

const WSOL: &str = "So11111111111111111111111111111111111111112";
const SECONDS_PER_YEAR: f64 = 31_557_600.0;
const LAMPORTS_PER_SOL: f64 = 1_000_000_000.0;

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct LstCarryConfig {
    pub rpc_url: String,
    pub poll_ms: u64,
    pub jupiter_url: String,
    pub hyperliquid_info_url: String,
    pub backpack_rest_url: String,
    pub lsts: Vec<LstEntry>,
    /// Trade sizes (in SOL) for the premium/discount checks.
    pub sizes_sol: Vec<f64>,
    pub perp_leverage: f64,
    pub holding_days: f64,
    /// Entry + exit costs of the carry (DEX spread, perp taker fees), in bps of notional.
    pub round_trip_cost_bps: f64,
    pub venues: Vec<SolVenue>,
    /// Position sizes (SOL) for the venue finder (`GET /v1/venues`) and carry capacity.
    /// Quotes come from the already-loaded pool snapshots, so extra sizes cost no RPC.
    pub venue_sizes_sol: Vec<f64>,
    /// Dry-runs atomic premium and instant-discount routes whose edge clears
    /// `min_profit_lamports + tip_lamports` (`[lst_carry.exec_dry_run]`). Never signs or sends.
    pub exec_dry_run: Option<crate::sol_dry_run::ExecDryRunConfig>,
    /// wSOL the route must gain on-chain (network fee plus margin). Required with `exec_dry_run`.
    pub min_profit_lamports: Option<u64>,
    pub tip_lamports: u64,
    /// LST loops (`loop:*` strategies): Kamino and JupLend lending markets.
    pub kamino_url: String,
    pub kamino_markets: Vec<String>,
    pub juplend_url: String,
    /// Share of a market's max LTV a loop is modelled at (a margin below the cap).
    pub loop_ltv_fraction: f64,
    /// Position size (SOL) whose venue book prices a loop's entry and exit.
    pub loop_reference_sol: f64,
    /// SOL utilization above which lending rates steepen (both venues kink near 90%).
    pub loop_kink_utilization: f64,
    pub lending_poll_ms: u64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct LstEntry {
    pub name: String,
    pub mint: String,
    /// State account: the SPL stake pool, the Marinade state, or the Infinity pool state.
    pub stake_pool: String,
    #[serde(default)]
    pub kind: LstKind,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LstKind {
    /// SPL stake pool (canonical or Sanctum deployment).
    #[default]
    Spl,
    /// Marinade mSOL.
    Marinade,
    /// Sanctum Infinity (INF), controller PoolState v2.
    Infinity,
}

fn lst(name: &str, mint: &str, stake_pool: &str) -> LstEntry {
    LstEntry {
        kind: LstKind::Spl,
        name: name.to_owned(),
        mint: mint.to_owned(),
        stake_pool: stake_pool.to_owned(),
    }
}

impl Default for LstCarryConfig {
    fn default() -> Self {
        Self {
            rpc_url: std::env::var("SOLANA_RPC_URL")
                .ok()
                .filter(|url| !url.trim().is_empty())
                .unwrap_or_else(|| "https://api.mainnet-beta.solana.com".to_owned()),
            poll_ms: 60_000,
            jupiter_url: JUPITER_QUOTE_URL.to_owned(),
            hyperliquid_info_url: "https://api.hyperliquid.xyz/info".to_owned(),
            backpack_rest_url: "https://api.backpack.exchange".to_owned(),
            // Mints and pools verified on-chain 2026-09-30 (sanctum-lst-list lst.toml + RPC).
            lsts: vec![
                lst(
                    "JitoSOL",
                    "J1toso1uCk3RLmjorhTtrVwY9HJ7X8V9yYac6Y7kGCPn",
                    "Jito4APyf642JPZPx3hGc6WWJ8zPKtRbRs4P815Awbb",
                ),
                lst(
                    "JupSOL",
                    "jupSoLaHXQiZZTSfEWMTRRgpnyFm8f6sZdosWBjx93v",
                    "8VpRhuxa7sUUepdY3kQiTmX9rS5vx4WgaXiAnXq4KCtr",
                ),
                lst(
                    "bSOL",
                    "bSo13r4TkiE4KumL71LsHTPpL2euBYLFx6h9HP3piy1",
                    "stk9ApL5HeVAwPLr3TLhDXdZS8ptVu7zp6ov8HFDuMi",
                ),
                lst(
                    "dSOL",
                    "Dso1bDeDjCQxTrWHqUUi63oBvV7Mdm6WaobLbQ7gnPQ",
                    "9mhGNSPArRMHpLDMSmxAvuoizBqtBGqYdT8WGuqgxNdn",
                ),
                lst(
                    "hSOL",
                    "he1iusmfkpAdwvxLNGV8Y1iSbj4rUy6yMhEA3fotn9A",
                    "3wK2g8ZdzAH8FJ7PKr2RcvGh7V9VYson5hrVsJM5Lmws",
                ),
                lst(
                    "bbSOL",
                    "Bybit2vBJGhPF52GBdNaQfUJ6ZpThSgHBobjWZpLPb4B",
                    "2aMLkB5p5gVvCwKkdSo5eZAL1WwhZbxezQr1wxiynRhq",
                ),
                lst(
                    "vSOL",
                    "vSoLxydx6akxyMD9XEcPvGYNGq6Nn66oqVb3UkGkei7",
                    "Fu9BYC6tWBo1KMKaP3CFoKfRhqv9akmy3DuYwnCyWiyC",
                ),
                LstEntry {
                    kind: LstKind::Marinade,
                    ..lst(
                        "mSOL",
                        "mSoLzYCxHdYgdzU16g5QSh3i5K3z3KZK7ytfqcJm7So",
                        "8szGkuLTAux9XMgZ2vtY39jVSowEcpBfFfD8hXSEqdGC",
                    )
                },
                LstEntry {
                    kind: LstKind::Infinity,
                    ..lst(
                        "INF",
                        "5oVNBeEEQvYi1cX3ir8Dx5n1P7pdxydbGF2X4TxVusJm",
                        "AYhux5gJzCoeoc1PoJ1VxwPDe22RwcvpHviLDD1oCGvW",
                    )
                },
            ],
            sizes_sol: vec![10.0, 100.0],
            perp_leverage: 1.0,
            holding_days: 30.0,
            round_trip_cost_bps: 20.0,
            venues: vec![
                SolVenue::MeteoraDlmm,
                SolVenue::RaydiumClmm,
                SolVenue::OrcaWhirlpool,
            ],
            venue_sizes_sol: vec![1.0, 10.0, 100.0, 1_000.0, 10_000.0],
            exec_dry_run: None,
            min_profit_lamports: None,
            tip_lamports: crate::sol_exec::JITO_MIN_TIP_LAMPORTS,
            kamino_url: "https://api.kamino.finance".to_owned(),
            // Main (SOL/BTC), Jito, Marinade and Solblaze markets: the ones with LST/SOL terms.
            kamino_markets: [
                "7u3HeHxYDLhnCoErrtycNokbQYbWGzLs6JSDqGAv5PfF",
                "H6rHXmXoCQvq8Ue81MqNh7ow5ysPa1dSozwW3PU1dDH6",
                "GVDUXFwS8uvBG35RjZv6Y8S1AkV5uASiMJ9qTUKqb5PL",
                "C7h9YnjPrDvNhe2cWWDhCu4CZEB1XTTH4RzjmsHuengV",
            ]
            .map(str::to_owned)
            .to_vec(),
            juplend_url: "https://api.jup.ag/lend/v1/borrow/vaults".to_owned(),
            loop_ltv_fraction: 0.9,
            loop_reference_sol: 100.0,
            loop_kink_utilization: 0.9,
            // The lending APIs cache for about 5 minutes; JupLend allows 0.5 req/s keyless.
            lending_poll_ms: 300_000,
        }
    }
}

/// SPL program IDs that own stake pools (canonical, Sanctum single, Sanctum multi).
const STAKE_POOL_PROGRAMS: [&str; 3] = [
    "SPoo1Ku8WFXoNDMHPsrGSTSG1Y47rzgn41SLUNakuHy",
    "SP12tWFxD9oJsVWNavTTBZvMbA6gkAmxtVgxdqvyvhY",
    "SPMBzsVUuoHA4Jm6KunbsotaahvVikZs1JyTW6iJvbn",
];

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, Deserialize)]
pub struct Fee {
    pub denominator: u64,
    pub numerator: u64,
}

impl Fee {
    pub fn rate(self) -> f64 {
        if self.denominator == 0 {
            0.0
        } else {
            self.numerator as f64 / self.denominator as f64
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct StakePool {
    /// Who may `DepositStake`: the pool's default PDA means anyone.
    pub stake_deposit_authority: Pubkey,
    /// `stake_withdraw_bump_seed`: bump of the withdraw authority PDA.
    pub withdraw_bump: u8,
    pub validator_list: Pubkey,
    pub reserve_stake: Pubkey,
    pub pool_mint: Pubkey,
    pub manager_fee_account: Pubkey,
    pub token_program_id: Pubkey,
    pub total_lamports: u64,
    pub pool_token_supply: u64,
    pub last_update_epoch: u64,
    pub epoch_fee: Fee,
    pub stake_deposit_fee: Fee,
    pub stake_withdrawal_fee: Fee,
    /// Percent (0-100) of the stake deposit fee paid to the referrer account.
    pub stake_referral_fee: u8,
    pub sol_deposit_authority: Option<Pubkey>,
    pub sol_deposit_fee: Fee,
    /// Percent (0-100) of the SOL deposit fee paid to the referrer account.
    pub sol_referral_fee: u8,
    pub sol_withdraw_authority: Option<Pubkey>,
    pub sol_withdrawal_fee: Fee,
    pub last_epoch_pool_token_supply: u64,
    pub last_epoch_total_lamports: u64,
}

struct Cursor<'a> {
    data: &'a [u8],
    at: usize,
}

impl Cursor<'_> {
    fn take(&mut self, len: usize) -> Result<&[u8]> {
        let slice = self
            .data
            .get(self.at..self.at + len)
            .context("stake pool account too short")?;
        self.at += len;
        Ok(slice)
    }
    fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn u64(&mut self) -> Result<u64> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into()?))
    }
    fn pubkey(&mut self) -> Result<Pubkey> {
        Ok(Pubkey::new_from_array(self.take(32)?.try_into()?))
    }
    fn fee(&mut self) -> Result<Fee> {
        Ok(Fee {
            denominator: self.u64()?,
            numerator: self.u64()?,
        })
    }
    fn option_pubkey(&mut self) -> Result<Option<Pubkey>> {
        match self.u8()? {
            0 => Ok(None),
            1 => Ok(Some(self.pubkey()?)),
            tag => bail!("invalid Option tag {tag}"),
        }
    }
    /// `FutureEpoch<Fee>`: 0 = None, 1 = One(Fee), 2 = Two(Fee).
    fn future_fee(&mut self) -> Result<Option<Fee>> {
        match self.u8()? {
            0 => Ok(None),
            1 | 2 => Ok(Some(self.fee()?)),
            tag => bail!("invalid FutureEpoch tag {tag}"),
        }
    }
    fn skip(&mut self, len: usize) -> Result<()> {
        self.take(len).map(|_| ())
    }
}

/// Parses `StakePool` in field order (state.rs:43).
pub fn decode_stake_pool(data: &[u8]) -> Result<StakePool> {
    let mut c = Cursor { data, at: 0 };
    ensure!(c.u8()? == 1, "account is not an initialized StakePool");
    c.skip(32 * 2)?; // manager, staker
    let stake_deposit_authority = c.pubkey()?;
    let withdraw_bump = c.u8()?;
    let validator_list = c.pubkey()?;
    let reserve_stake = c.pubkey()?;
    let pool_mint = c.pubkey()?;
    let manager_fee_account = c.pubkey()?;
    let token_program_id = c.pubkey()?;
    let total_lamports = c.u64()?;
    let pool_token_supply = c.u64()?;
    let last_update_epoch = c.u64()?;
    c.skip(48)?; // lockup
    let epoch_fee = c.fee()?;
    c.future_fee()?; // next_epoch_fee
    c.option_pubkey()?; // preferred_deposit_validator_vote_address
    c.option_pubkey()?; // preferred_withdraw_validator_vote_address
    let stake_deposit_fee = c.fee()?;
    let stake_withdrawal_fee = c.fee()?;
    c.future_fee()?; // next_stake_withdrawal_fee
    let stake_referral_fee = c.u8()?;
    let sol_deposit_authority = c.option_pubkey()?;
    let sol_deposit_fee = c.fee()?;
    let sol_referral_fee = c.u8()?;
    let sol_withdraw_authority = c.option_pubkey()?;
    let sol_withdrawal_fee = c.fee()?;
    c.future_fee()?; // next_sol_withdrawal_fee
    Ok(StakePool {
        stake_deposit_authority,
        withdraw_bump,
        validator_list,
        reserve_stake,
        pool_mint,
        manager_fee_account,
        token_program_id,
        total_lamports,
        pool_token_supply,
        last_update_epoch,
        epoch_fee,
        stake_deposit_fee,
        stake_withdrawal_fee,
        stake_referral_fee,
        sol_deposit_authority,
        sol_deposit_fee,
        sol_referral_fee,
        sol_withdraw_authority,
        sol_withdrawal_fee,
        last_epoch_pool_token_supply: c.u64()?,
        last_epoch_total_lamports: c.u64()?,
    })
}

impl StakePool {
    /// SOL per LST now.
    pub fn rate(&self) -> Option<f64> {
        (self.pool_token_supply > 0)
            .then(|| self.total_lamports as f64 / self.pool_token_supply as f64)
    }

    fn last_epoch_rate(&self) -> Option<f64> {
        (self.last_epoch_pool_token_supply > 0).then(|| {
            self.last_epoch_total_lamports as f64 / self.last_epoch_pool_token_supply as f64
        })
    }

    /// Compounded APY from the last epoch's growth.
    pub fn apy(&self, epochs_per_year: f64) -> Option<f64> {
        let growth = self.rate()? / self.last_epoch_rate()?;
        (growth > 0.0).then(|| growth.powf(epochs_per_year) - 1.0)
    }
}

/// Clock (slot, epoch_start_timestamp, epoch, leader_schedule_epoch, unix_timestamp)
/// and EpochSchedule (slots_per_epoch, offset, warmup, first_normal_epoch, first_normal_slot).
pub fn epochs_per_year(clock: &[u8], schedule: &[u8]) -> Result<(u64, f64)> {
    let word = |data: &[u8], offset: usize| -> Result<u64> {
        Ok(u64::from_le_bytes(
            data.get(offset..offset + 8)
                .context("sysvar too short")?
                .try_into()?,
        ))
    };
    let slot = word(clock, 0)?;
    let epoch_start = word(clock, 8)? as i64;
    let epoch = word(clock, 16)?;
    let now = word(clock, 32)? as i64;
    let slots_per_epoch = word(schedule, 0)?;
    let first_normal_slot = word(schedule, 25)?;
    ensure!(slots_per_epoch > 0, "slots_per_epoch is zero");
    let slot_index = slot.saturating_sub(first_normal_slot) % slots_per_epoch;
    ensure!(
        slot_index > 1_000 && now > epoch_start,
        "too early in the epoch to measure its length"
    );
    let seconds_per_slot = (now - epoch_start) as f64 / slot_index as f64;
    Ok((
        epoch,
        SECONDS_PER_YEAR / (seconds_per_slot * slots_per_epoch as f64),
    ))
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Funding {
    /// Annualised rate the short receives.
    pub short_apy: f64,
    pub venue: &'static str,
}

async fn fetch_funding(
    http: &reqwest::Client,
    config: &LstCarryConfig,
) -> (Vec<Funding>, Option<f64>) {
    let mut out = Vec::new();
    let mut sol_usd = None;
    // Hyperliquid core perps: `funding` is the hourly rate.
    let hyperliquid = hyperliquid_sol(http, &config.hyperliquid_info_url).await;
    if let Some((rate, mark)) = hyperliquid {
        if let Some(rate) = rate {
            out.push(Funding {
                short_apy: annualise_funding(rate, 1.0),
                venue: "hyperliquid",
            });
        }
        sol_usd = mark;
    }
    // Backpack: `fundingRate` is per `fundingInterval` (ms) from /markets.
    let base = config.backpack_rest_url.trim_end_matches('/');
    let interval_hours = async {
        let markets: Value = http
            .get(format!("{base}/api/v1/markets"))
            .send()
            .await
            .ok()?
            .json()
            .await
            .ok()?;
        let market = markets
            .as_array()?
            .iter()
            .find(|m| m["symbol"] == "SOL_USDC_PERP")?;
        let interval_ms = market["fundingInterval"]
            .as_u64()
            .or_else(|| market["fundingInterval"].as_str()?.parse().ok())?;
        Some(interval_ms as f64 / 3_600_000.0)
    }
    .await;
    let rate = async {
        let marks: Value = http
            .get(format!("{base}/api/v1/markPrices"))
            .query(&[("symbol", "SOL_USDC_PERP")])
            .send()
            .await
            .ok()?
            .json()
            .await
            .ok()?;
        marks.as_array()?.first()?["fundingRate"]
            .as_str()?
            .parse::<f64>()
            .ok()
    }
    .await;
    if let (Some(rate), Some(hours)) = (rate, interval_hours) {
        out.push(Funding {
            short_apy: annualise_funding(rate, hours),
            venue: "backpack",
        });
    }
    (out, sol_usd)
}

struct LstRuntime {
    entry: LstEntry,
    stake_pool: Pubkey,
    mint: Pubkey,
    pools: PairRuntime,
    /// First (epoch, rate) observed in the latest epoch, for LSTs whose state
    /// keeps no last-epoch snapshot (Marinade, Infinity).
    history: std::sync::Mutex<Option<(u64, f64)>>,
    observed_apy: std::sync::Mutex<Option<f64>>,
}

struct LstPoolsReady {
    entry: LstEntry,
    stake_pool: Pubkey,
    mint: Pubkey,
    pools: PairRuntime,
}

fn new_lst_runtime(config: &LstCarryConfig, entry: LstEntry, max_size: f64) -> Result<LstRuntime> {
    let pools = PairRuntime::new(AtomicPairConfig {
        name: entry.name.clone(),
        base_mint: entry.mint.clone(),
        quote_mint: WSOL.to_owned(),
        base_decimals: 9,
        quote_decimals: 9,
        min_quote_in: "1".to_owned(),
        max_quote_in: format!("{max_size}"),
        grid_points: 24,
        pools: Vec::new(),
        venues: config.venues.clone(),
    })?;
    Ok(LstRuntime {
        stake_pool: Pubkey::from_str(&entry.stake_pool)?,
        mint: Pubkey::from_str(&entry.mint)?,
        entry,
        pools,
        history: std::sync::Mutex::new(None),
        observed_apy: std::sync::Mutex::new(None),
    })
}

/// Include every Sanctum-listed SPL pool in the carry scan while preserving
/// configured non-SPL LSTs and avoiding duplicate mint/pool runtimes.
fn merge_sanctum_lsts(
    configured: &[LstEntry],
    listed: &[crate::stake_pools::ListedLst],
) -> Vec<LstEntry> {
    let mut entries = configured.to_vec();
    for lst in listed {
        let mint = lst.mint.to_string();
        let stake_pool = lst.pool.to_string();
        if entries
            .iter()
            .any(|entry| entry.mint == mint || entry.stake_pool == stake_pool)
        {
            continue;
        }
        entries.push(LstEntry {
            name: lst.symbol.clone(),
            mint,
            stake_pool,
            kind: LstKind::Spl,
        });
    }
    entries
}

async fn discover_lst_pools(
    config: LstCarryConfig,
    http: reqwest::Client,
    ready_tx: tokio::sync::mpsc::UnboundedSender<LstPoolsReady>,
    max_size: f64,
) {
    // Fetch the registry concurrently with the configured/core LST discovery.
    let list_http = http.clone();
    let list_task =
        tokio::spawn(async move { crate::stake_pools::fetch_sanctum_list(&list_http).await });
    for entry in config.lsts.iter().cloned() {
        let mut runtime = match new_lst_runtime(&config, entry.clone(), max_size) {
            Ok(runtime) => runtime,
            Err(error) => {
                eprintln!(
                    "{}: unable to initialize LST pool discovery: {error:#}",
                    entry.name
                );
                continue;
            }
        };
        runtime.pools.discover(&http, &config.jupiter_url).await;
        let ready = LstPoolsReady {
            entry,
            stake_pool: runtime.stake_pool,
            mint: runtime.mint,
            pools: runtime.pools,
        };
        if ready_tx.send(ready).is_err() {
            return;
        }
    }

    let listed = match list_task.await {
        Ok(Ok(listed)) => listed,
        Ok(Err(error)) => {
            eprintln!("LST pool discovery: Sanctum list unavailable: {error:#}");
            return;
        }
        Err(error) => {
            eprintln!("LST pool discovery: Sanctum list task failed: {error}");
            return;
        }
    };
    let entries = merge_sanctum_lsts(&config.lsts, &listed);
    for entry in entries.into_iter().skip(config.lsts.len()) {
        let mut runtime = match new_lst_runtime(&config, entry.clone(), max_size) {
            Ok(runtime) => runtime,
            Err(error) => {
                eprintln!(
                    "{}: unable to initialize LST pool discovery: {error:#}",
                    entry.name
                );
                continue;
            }
        };
        runtime.pools.discover(&http, &config.jupiter_url).await;
        let ready = LstPoolsReady {
            entry,
            stake_pool: runtime.stake_pool,
            mint: runtime.mint,
            pools: runtime.pools,
        };
        if ready_tx.send(ready).is_err() {
            return;
        }
    }
}

pub async fn run(config: LstCarryConfig, radar: Arc<Radar>) -> Result<()> {
    ensure!(
        config.poll_ms >= 10_000,
        "lst_carry.poll_ms must be at least 10000"
    );
    let rpc = RpcClient::new(config.rpc_url.clone())?;
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()?;
    radar.set_health(
        "stake pool profiles",
        false,
        "loading Sanctum's LST list and on-chain profiles",
    );
    tokio::spawn(crate::stake_pools::refresh_loop(
        rpc.clone(),
        http.clone(),
        radar.clone(),
        Vec::new(),
    ));
    let max_size = config.sizes_sol.iter().cloned().fold(0.0, f64::max);
    // Publish configured LST snapshots immediately. Jupiter discovery is rate
    // limited and the full Sanctum list has hundreds of entries, so run it in
    // the background and attach each completed pool set as it arrives.
    let mut lsts = config
        .lsts
        .iter()
        .cloned()
        .map(|entry| new_lst_runtime(&config, entry, max_size))
        .collect::<Result<Vec<_>>>()?;
    let (pool_tx, mut pool_rx) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(discover_lst_pools(
        config.clone(),
        http.clone(),
        pool_tx,
        max_size,
    ));
    let exec = match config
        .exec_dry_run
        .clone()
        .filter(|exec| !exec.simulate_as.trim().is_empty())
    {
        Some(exec) => {
            let min_profit = config.min_profit_lamports.filter(|lamports| *lamports > 0).context(
                "lst_carry.exec_dry_run needs a positive min_profit_lamports; a zero minimum is refused",
            )?;
            eprintln!("LST dry-run executor on: simulates atomic premium/discount routes, never signs or sends");
            Some(LstExec {
                queue: crate::sol_dry_run::spawn(
                    exec.clone(),
                    rpc.clone(),
                    radar.clone(),
                    None,
                    None,
                ),
                simulate_as: exec.simulate_as,
                min_profit,
                tip: config.tip_lamports,
            })
        }
        None => None,
    };
    eprintln!(
        "LST strategy lane started for {} configured LSTs (read-only); pool discovery continues in the background",
        lsts.len()
    );
    let sources = crate::lending::LendingSources {
        kamino_url: config.kamino_url.clone(),
        kamino_markets: config.kamino_markets.clone(),
        juplend_url: config.juplend_url.clone(),
        kink_utilization: config.loop_kink_utilization,
    };
    let mut lending: Vec<crate::lending::LendingMarket> = Vec::new();
    let mut lending_at: Option<std::time::Instant> = None;
    let mut ticker = tokio::time::interval(Duration::from_millis(config.poll_ms));
    loop {
        ticker.tick().await;
        while let Ok(ready) = pool_rx.try_recv() {
            if let Some(existing) = lsts.iter_mut().find(|lst| lst.mint == ready.mint) {
                existing.pools = ready.pools;
            } else {
                lsts.push(LstRuntime {
                    entry: ready.entry,
                    stake_pool: ready.stake_pool,
                    mint: ready.mint,
                    pools: ready.pools,
                    history: std::sync::Mutex::new(None),
                    observed_apy: std::sync::Mutex::new(None),
                });
            }
        }
        if lending_at.is_none_or(|at| at.elapsed() >= Duration::from_millis(config.lending_poll_ms))
        {
            let (markets, errors) = crate::lending::fetch(&http, &sources).await;
            radar.set_health(
                "lending markets",
                errors.is_empty(),
                format!(
                    "{} LST/SOL markets{}",
                    markets.len(),
                    if errors.is_empty() {
                        String::new()
                    } else {
                        format!("; {}", errors.join("; "))
                    }
                ),
            );
            refresh_lending(&mut lending, markets, &radar);
            lending_at = Some(std::time::Instant::now());
        }
        if let Err(error) = tick(&config, &rpc, &http, &lsts, &radar, exec.as_ref(), &lending).await
        {
            radar.set_health("lst strategies", false, format!("{error:#}"));
        }
    }
}

fn refresh_lending<T>(lending: &mut Vec<T>, markets: Vec<T>, radar: &Radar) {
    // A failed or partial fetch cannot keep yesterday's terms actionable.
    // Withdraw all loop estimates before tick recomputes the refreshed set.
    radar.clear_strategy_prefix("loop:");
    *lending = markets;
}

/// Everything the strategies need from one LST, independent of its program.
#[derive(Debug, Clone, PartialEq)]
pub struct LstView {
    /// SOL per LST; `None` when the state is not current for this epoch.
    pub rate: Option<f64>,
    pub staking_apy: Option<f64>,
    pub apy_source: &'static str,
    /// Fee when a permissionless SOL deposit mints at `rate`; `None` if that path
    /// is permissioned, paused or not verified.
    pub deposit_fee: Option<f64>,
    /// Fee of the verified redeem-at-rate path (withdraw stake / delayed unstake).
    pub redeem_fee: Option<f64>,
    /// Fee of an instant `WithdrawSol` from the pool's reserve (SPL pools without
    /// a SOL withdraw authority); the reserve caps the size.
    pub instant_redeem_fee: Option<f64>,
    pub reward_fee_pct: Option<f64>,
}

const MARINADE_PROGRAM: &str = "MarBmsSgKXdrN1egZf5sqe1TMai9K1rChYNDJgjq7aD";
const INFINITY_PROGRAM: &str = "5ocnV1qiCgaQR8Jb8xWnVbApfaygJ8tNoZfgPwsgx9kx";

fn u64_at(data: &[u8], offset: usize) -> Result<u64> {
    Ok(u64::from_le_bytes(
        data.get(offset..offset + 8)
            .context("account too short")?
            .try_into()?,
    ))
}

fn u32_at(data: &[u8], offset: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(
        data.get(offset..offset + 4)
            .context("account too short")?
            .try_into()?,
    ))
}

/// Marinade `State` (offsets include the 8-byte discriminator; liquid-staking-program
/// state/mod.rs:30-102). Exact rate = total_virtual_staked_lamports / msol_supply,
/// where virtual staked = active + delayed cooling down + emergency cooling down
/// + available reserve − circulating tickets (mod.rs:208-233).
#[derive(Debug, Clone, PartialEq)]
pub struct MarinadeState {
    pub msol_mint: Pubkey,
    pub virtual_staked_lamports: u64,
    pub msol_supply: u64,
    pub paused: bool,
    /// FeeCents (1,000,000 = 100%).
    pub delayed_unstake_fee: f64,
    /// `None` when the variable-size field before it is not in its `Done` state.
    pub deposit_sol_fee: Option<f64>,
}

pub fn decode_marinade(data: &[u8]) -> Result<MarinadeState> {
    let active = u64_at(data, 376)?;
    let delayed_cooling = u64_at(data, 226)?;
    let emergency_cooling = u64_at(data, 568)?;
    let reserve = u64_at(data, 496)?;
    let tickets = u64_at(data, 528)?;
    let under_control = active
        .checked_add(delayed_cooling)
        .and_then(|v| v.checked_add(emergency_cooling))
        .and_then(|v| v.checked_add(reserve))
        .context("Marinade balance overflow")?;
    const DELINQUENT_UPGRADER_DONE: u8 = 2;
    Ok(MarinadeState {
        msol_mint: Pubkey::new_from_array(
            data.get(8..40).context("account too short")?.try_into()?,
        ),
        virtual_staked_lamports: under_control.saturating_sub(tickets),
        msol_supply: u64_at(data, 504)?,
        paused: *data.get(608).context("account too short")? != 0,
        delayed_unstake_fee: f64::from(u32_at(data, 609)?) / 1_000_000.0,
        deposit_sol_fee: (data.get(638) == Some(&DELINQUENT_UPGRADER_DONE))
            .then(|| u32_at(data, 639).map(|fee| f64::from(fee) / 1_000_000.0))
            .transpose()?,
    })
}

/// Sanctum Infinity controller `PoolStateV2` (inf-1.5 controller/core/src/accounts/
/// pool_state/v2.rs:19-44, repr(C), no discriminator). SOL value owed to LPs =
/// total_sol_value − withheld_lamports − protocol_fee_lamports (docs/v2/README.md:29).
#[derive(Debug, Clone, PartialEq)]
pub struct InfinityState {
    pub lp_token_mint: Pubkey,
    pub lp_sol_value: u64,
    pub is_disabled: bool,
}

pub fn decode_infinity(data: &[u8]) -> Result<InfinityState> {
    ensure!(
        data.len() == 240 && data[12] == 2,
        "not an Infinity PoolState v2 account"
    );
    let total = u64_at(data, 0)?;
    let withheld = u64_at(data, 216)?;
    let protocol_fees = u64_at(data, 224)?;
    Ok(InfinityState {
        lp_token_mint: Pubkey::new_from_array(data[144..176].try_into()?),
        lp_sol_value: total.saturating_sub(withheld).saturating_sub(protocol_fees),
        is_disabled: data[13] != 0,
    })
}

/// APY from the first rates observed in two different epochs.
fn observed_apy(previous: (u64, f64), current: (u64, f64), epochs_per_year: f64) -> Option<f64> {
    let epochs = current.0.checked_sub(previous.0).filter(|e| *e > 0)? as f64;
    let growth = current.1 / previous.1;
    (growth > 0.0).then(|| growth.powf(epochs_per_year / epochs) - 1.0)
}

impl LstRuntime {
    fn keys(&self) -> Vec<Pubkey> {
        match self.entry.kind {
            LstKind::Infinity => vec![self.stake_pool, self.mint],
            _ => vec![self.stake_pool],
        }
    }

    /// Tracks the first rate seen in each epoch and returns the latest observed APY.
    fn observe(&self, epoch: u64, rate: f64, epochs_per_year: f64) -> Option<f64> {
        let mut history = self.history.lock().unwrap_or_else(|p| p.into_inner());
        let mut apy = self.observed_apy.lock().unwrap_or_else(|p| p.into_inner());
        match *history {
            Some((seen, _)) if seen == epoch => {}
            Some(previous) => {
                *apy = observed_apy(previous, (epoch, rate), epochs_per_year);
                *history = Some((epoch, rate));
            }
            None => *history = Some((epoch, rate)),
        }
        *apy
    }

    fn view(
        &self,
        accounts: &[Option<solana_sdk::account::Account>],
        epoch: u64,
        epochs_per_year: f64,
    ) -> Result<LstView> {
        let account = accounts[0]
            .as_ref()
            .with_context(|| format!("{}: state account missing", self.entry.name))?;
        let owner_is = |program: &str| account.owner.to_string() == program;
        match self.entry.kind {
            LstKind::Spl => {
                ensure!(
                    STAKE_POOL_PROGRAMS.iter().any(|p| owner_is(p)),
                    "{}: not a stake pool",
                    self.entry.name
                );
                let pool = decode_stake_pool(&account.data)?;
                ensure!(
                    pool.pool_mint == self.mint,
                    "{}: stake pool mint mismatch",
                    self.entry.name
                );
                let current = pool.last_update_epoch == epoch;
                Ok(LstView {
                    rate: pool.rate().filter(|_| current),
                    staking_apy: pool.apy(epochs_per_year).filter(|_| current),
                    apy_source: if current {
                        "stake pool last-epoch growth"
                    } else {
                        "stake pool not updated this epoch"
                    },
                    deposit_fee: pool
                        .sol_deposit_authority
                        .is_none()
                        .then(|| pool.sol_deposit_fee.rate()),
                    redeem_fee: Some(pool.stake_withdrawal_fee.rate()),
                    instant_redeem_fee: pool
                        .sol_withdraw_authority
                        .is_none()
                        .then(|| pool.sol_withdrawal_fee.rate()),
                    reward_fee_pct: Some(pool.epoch_fee.rate() * 100.0),
                })
            }
            LstKind::Marinade => {
                ensure!(owner_is(MARINADE_PROGRAM), "mSOL: not the Marinade state");
                let state = decode_marinade(&account.data)?;
                ensure!(
                    state.msol_mint == self.mint && state.msol_supply > 0,
                    "mSOL: state mint mismatch"
                );
                let rate = state.virtual_staked_lamports as f64 / state.msol_supply as f64;
                let apy = self.observe(epoch, rate, epochs_per_year);
                Ok(LstView {
                    rate: Some(rate),
                    staking_apy: apy,
                    apy_source: if apy.is_some() {
                        "observed across an epoch boundary"
                    } else {
                        "pending: needs one epoch boundary"
                    },
                    deposit_fee: state.deposit_sol_fee.filter(|_| !state.paused),
                    redeem_fee: Some(state.delayed_unstake_fee),
                    instant_redeem_fee: None,
                    reward_fee_pct: None,
                })
            }
            LstKind::Infinity => {
                ensure!(
                    owner_is(INFINITY_PROGRAM),
                    "INF: not the Infinity pool state"
                );
                let state = decode_infinity(&account.data)?;
                ensure!(
                    state.lp_token_mint == self.mint,
                    "INF: pool state mint mismatch"
                );
                let mint = accounts[1].as_ref().context("INF: mint missing")?;
                let supply = u64_at(&mint.data, 36)?;
                ensure!(
                    supply > 0 && !state.is_disabled,
                    "INF: pool disabled or empty"
                );
                let rate = state.lp_sol_value as f64 / supply as f64;
                let apy = self.observe(epoch, rate, epochs_per_year);
                Ok(LstView {
                    rate: Some(rate),
                    staking_apy: apy,
                    apy_source: if apy.is_some() {
                        "observed across an epoch boundary"
                    } else {
                        "pending: needs one epoch boundary"
                    },
                    // Infinity's mint/redeem fees live in its pricing program, not yet verified.
                    deposit_fee: None,
                    redeem_fee: None,
                    instant_redeem_fee: None,
                    reward_fee_pct: None,
                })
            }
        }
    }
}

async fn tick(
    config: &LstCarryConfig,
    rpc: &RpcClient,
    http: &reqwest::Client,
    lsts: &[LstRuntime],
    radar: &Radar,
    exec: Option<&LstExec>,
    lending: &[crate::lending::LendingMarket],
) -> Result<()> {
    let mut keys: Vec<Pubkey> = Vec::new();
    let mut ranges = Vec::new();
    for lst in lsts {
        let start = keys.len();
        keys.extend(lst.keys());
        ranges.push(start..keys.len());
    }
    keys.extend([sysvar::clock::ID, sysvar::epoch_schedule::ID]);
    let mut accounts = Vec::with_capacity(keys.len());
    for chunk in keys.chunks(100) {
        let batch = rpc
            .get_multiple_accounts(chunk, None)
            .await
            .context("reading LST strategy accounts")?;
        ensure!(
            batch.accounts.len() == chunk.len(),
            "LST strategy RPC returned {} accounts for a {}-key batch",
            batch.accounts.len(),
            chunk.len()
        );
        accounts.extend(batch.accounts);
    }
    let sysvars = &accounts[keys.len() - 2..];
    let (clock, schedule) = (
        sysvars[0].as_ref().context("Clock")?,
        sysvars[1].as_ref().context("EpochSchedule")?,
    );
    let (epoch, epochs_per_year) = epochs_per_year(&clock.data, &schedule.data)?;
    let (funding, sol_usd) = fetch_funding(http, config).await;
    let best_funding = funding
        .iter()
        .cloned()
        .max_by(|a, b| a.short_apy.total_cmp(&b.short_apy));
    let now = now_unix_ms();
    let mut reported = 0;
    let mut failures = Vec::new();
    for (lst, range) in lsts.iter().zip(ranges) {
        // One LST's bad account must not blank the others.
        let view = match lst.view(&accounts[range], epoch, epochs_per_year) {
            Ok(view) => view,
            Err(error) => {
                failures.push(format!("{error:#}"));
                continue;
            }
        };
        let quoters = load_quoters(rpc, lst).await;
        let books = venue_books(
            config,
            &quoters,
            &view,
            &lst.entry.name,
            SECONDS_PER_YEAR / epochs_per_year,
        );
        let context = CarryContext {
            funding: best_funding,
            all_funding: &funding,
            epochs_per_year,
            books: &books,
            sol_usd,
        };
        publish_carry(config, lst, &view, &context, radar, now);
        publish_loops(config, lst, &view, &books, lending, sol_usd, radar, now);
        let edges = publish_premium_discount(config, &quoters, lst, &view, sol_usd, radar, now);
        if let Some(exec) = exec {
            queue_dry_runs(config, rpc, http, exec, &lst.entry.name, &edges);
        }
        reported += 1;
    }
    radar.set_health(
        "lst strategies",
        reported > 0,
        format!(
            "{reported} LSTs, epoch {epoch}, {epochs_per_year:.1} epochs/yr, {} funding sources{}",
            funding.len(),
            if failures.is_empty() {
                String::new()
            } else {
                format!("; {}", failures.join("; "))
            }
        ),
    );
    Ok(())
}

/// Per-tick inputs of a carry snapshot beyond the LST's own state.
struct CarryContext<'a> {
    /// The venue paying the short the most; the carry hedges there.
    funding: Option<Funding>,
    /// Every venue with a funding rate this tick, for `hedge_venues`.
    all_funding: &'a [Funding],
    epochs_per_year: f64,
    /// Venue books at `venue_sizes_sol`, from the same pool snapshots as the premium/discount checks.
    books: &'a [VenueBook],
    sol_usd: Option<f64>,
}

fn publish_carry(
    config: &LstCarryConfig,
    lst: &LstRuntime,
    view: &LstView,
    context: &CarryContext,
    radar: &Radar,
    now: u64,
) {
    let (funding, epochs_per_year) = (context.funding, context.epochs_per_year);
    // The APY below subtracts `round_trip_cost_bps`; it holds up to the largest
    // tested size whose measured best instant round trip is within that figure.
    let capacity_sol = lst_venues::capacity_sol(context.books, config.round_trip_cost_bps);
    let mut risks = vec![
        "funding is variable and can turn negative (shorts pay)".to_owned(),
        "LST can trade below redemption value when exiting (depeg)".to_owned(),
        "perp margin: a sharp SOL rally consumes short collateral at low leverage".to_owned(),
    ];
    if capacity_sol.is_none() && !context.books.is_empty() {
        risks.push(format!(
            "measured round trip exceeds the assumed {} bps even at the smallest tested size",
            config.round_trip_cost_bps
        ));
    }
    let net = view.staking_apy.zip(funding).map(|(staking, funding)| {
        DeltaNeutral {
            staking_apy: staking,
            short_funding_apy: funding.short_apy,
            perp_leverage: config.perp_leverage,
            round_trip_cost: config.round_trip_cost_bps / 10_000.0,
            holding_days: config.holding_days,
        }
        .net_apy()
    });
    radar.set_strategy(StrategySnapshot {
        id: format!("carry:{}", lst.entry.name),
        name: format!("{} + short SOL-PERP (delta-neutral)", lst.entry.name),
        kind: StrategyKind::Carry,
        apy_pct: net.map(|apy| apy * 100.0),
        edge_bps: None,
        capacity_usd: capacity_sol.zip(context.sol_usd).map(|(sol, usd)| sol * usd),
        status: match (view.staking_apy, funding) {
            (None, _) => format!("staking APY {}", view.apy_source),
            (_, None) => "no funding data".to_owned(),
            (Some(_), Some(f)) => format!("short on {}", f.venue),
        },
        inputs: json!({
            "sol_per_lst": view.rate,
            "staking_apy_pct": view.staking_apy.map(|a| a * 100.0),
            "staking_apy_source": view.apy_source,
            "short_funding_apy_pct": funding.map(|f| f.short_apy * 100.0),
            "perp_venue": funding.map(|f| f.venue),
            "hedge_venues": view.staking_apy.map(|staking| hedge_venues(config, staking, context.all_funding)),
            "perp_leverage": config.perp_leverage,
            "round_trip_cost_bps": config.round_trip_cost_bps,
            "holding_days": config.holding_days,
            "epochs_per_year": epochs_per_year,
            "pool_reward_fee_pct": view.reward_fee_pct,
            "sol_usd": context.sol_usd,
            "capacity_sol": capacity_sol,
            "capacity_rule": "largest tested size whose measured best instant round trip <= round_trip_cost_bps",
            "venue_books": context.books,
        }),
        risks,
        updated_at_unix_ms: now,
    });
}

async fn load_quoters(rpc: &RpcClient, lst: &LstRuntime) -> Vec<Box<dyn PoolQuoter>> {
    let mut quoters: Vec<Box<dyn PoolQuoter>> = Vec::new();
    for (venue, address) in lst.pools.pools() {
        if let Ok(quoter) = load_pool(rpc, *venue, *address, lst.pools.pair()).await {
            quoters.push(quoter);
        }
    }
    quoters
}

/// One venue book per `venue_sizes_sol` size. Empty when the exchange rate is unknown.
fn venue_books(
    config: &LstCarryConfig,
    quoters: &[Box<dyn PoolQuoter>],
    view: &LstView,
    name: &str,
    epoch_secs: f64,
) -> Vec<VenueBook> {
    let Some(rate) = view.rate else {
        return Vec::new();
    };
    config
        .venue_sizes_sol
        .iter()
        .map(|&size| {
            lst_venues::book(
                name,
                size,
                rate,
                venue_routes(quoters, view, rate, size, epoch_secs),
            )
        })
        .collect()
}

/// Every way in and out at `size_sol`: stake-pool deposit and unstake where the
/// path is verified, plus a DEX buy and sell on each loaded pool (base = LST,
/// quote = SOL, both 9 decimals).
fn venue_routes(
    quoters: &[Box<dyn PoolQuoter>],
    view: &LstView,
    rate: f64,
    size_sol: f64,
    epoch_secs: f64,
) -> Vec<VenueRoute> {
    let route = |venue: String, kind, side, received, wait_secs| VenueRoute {
        venue,
        kind,
        side,
        size_sol,
        received,
        wait_secs,
    };
    let mut routes = Vec::new();
    if let Some(fee) = view.deposit_fee {
        routes.push(route(
            "stake_pool".to_owned(),
            RouteKind::Deposit,
            VenueSide::Enter,
            size_sol / rate * (1.0 - fee),
            0.0,
        ));
    }
    if let Some(fee) = view.redeem_fee {
        // Waits for stake deactivation: at most one epoch.
        routes.push(route(
            "stake_pool".to_owned(),
            RouteKind::Unstake,
            VenueSide::Exit,
            size_sol * (1.0 - fee),
            epoch_secs,
        ));
    }
    let sol_in = (size_sol * LAMPORTS_PER_SOL) as u64;
    let lst_held = (size_sol / rate * LAMPORTS_PER_SOL) as u64;
    for quoter in quoters {
        let label = format!("{}:{}", quoter.venue(), quoter.pool_address());
        if let Some(lst_out) = quoter.quote_exact_in(false, sol_in) {
            routes.push(route(
                label.clone(),
                RouteKind::Dex,
                VenueSide::Enter,
                lst_out as f64 / LAMPORTS_PER_SOL,
                0.0,
            ));
        }
        if let Some(sol_out) = quoter.quote_exact_in(true, lst_held) {
            routes.push(route(
                label,
                RouteKind::Dex,
                VenueSide::Exit,
                sol_out as f64 / LAMPORTS_PER_SOL,
                0.0,
            ));
        }
    }
    routes
}

/// Best atomic edges this tick, for the dry-run executor: (direction, edge bps, size SOL, pool).
type AtomicEdges = Vec<(crate::lst_exec::Direction, f64, f64, String)>;

fn publish_premium_discount(
    config: &LstCarryConfig,
    quoters: &[Box<dyn PoolQuoter>],
    lst: &LstRuntime,
    view: &LstView,
    sol_usd: Option<f64>,
    radar: &Radar,
    now: u64,
) -> AtomicEdges {
    let Some(rate) = view.rate else {
        return Vec::new();
    };
    // Premium: a permissionless SOL deposit mints at the rate, then sell on the DEX.
    let premium_best = view.deposit_fee.and_then(|fee| {
        best_edge(quoters, &config.sizes_sol, |quoter, sol_in| {
            let minted = (sol_in as f64 / rate * (1.0 - fee)) as u64;
            quoter
                .quote_exact_in(true, minted)
                .map(|sol_out| sol_out as f64)
        })
    });
    // Discount: buy on the DEX, redeem at the rate through the verified path (fee, epoch wait).
    let discount_best = view.redeem_fee.and_then(|fee| {
        best_edge(quoters, &config.sizes_sol, |quoter, sol_in| {
            quoter
                .quote_exact_in(false, sol_in)
                .map(|lst_out| lst_out as f64 * rate * (1.0 - fee))
        })
    });
    // Instant discount: buy on the DEX, redeem at once with WithdrawSol (atomic; reserve-limited).
    let instant_best = view.instant_redeem_fee.and_then(|fee| {
        best_edge(quoters, &config.sizes_sol, |quoter, sol_in| {
            quoter
                .quote_exact_in(false, sol_in)
                .map(|lst_out| lst_out as f64 * rate * (1.0 - fee))
        })
    });
    let edges: AtomicEdges = [
        (crate::lst_exec::Direction::Premium, &premium_best),
        (crate::lst_exec::Direction::Discount, &instant_best),
    ]
    .into_iter()
    .filter_map(|(direction, best)| {
        best.as_ref()
            .map(|(edge, size, pool)| (direction, *edge, *size, pool.clone()))
    })
    .collect();
    let name = &lst.entry.name;
    for (id, label, best, path_fee, risks, missing_path) in [
        (
            format!("lst_premium:{name}"),
            format!("{name} premium: deposit SOL → sell {name} (atomic)"),
            premium_best,
            view.deposit_fee,
            vec!["atomic in one transaction; still pays network fee and tip".to_owned()],
            "SOL deposit is permissioned, paused or not verified for this LST",
        ),
        (
            format!("lst_discount:{name}"),
            format!("{name} discount: buy {name} → unstake"),
            discount_best,
            view.redeem_fee,
            vec![
                "not atomic: capital waits for stake deactivation at the epoch boundary".to_owned(),
                "includes the protocol's unstake/withdrawal fee".to_owned(),
            ],
            "redeem-at-rate path not verified for this LST",
        ),
        (
            format!("lst_discount_instant:{name}"),
            format!("{name} discount: buy {name} → instant WithdrawSol (atomic)"),
            instant_best,
            view.instant_redeem_fee,
            vec![
                "atomic in one transaction; still pays network fee and tip".to_owned(),
                "the pool's reserve caps the size; checked when the route is built".to_owned(),
            ],
            "instant SOL withdrawal is permissioned or not an SPL stake pool",
        ),
    ] {
        let status = match (&best, path_fee) {
            (_, None) => missing_path.to_owned(),
            (Some((edge, _, _)), _) if *edge > 0.0 => {
                "positive edge before transaction costs".to_owned()
            }
            (Some(_), _) => "no edge: DEX price within redemption fees".to_owned(),
            (None, _) if quoters.is_empty() => {
                "no DEX pool found on the configured venues".to_owned()
            }
            (None, _) => "pools too thin to fill the configured sizes".to_owned(),
        };
        radar.set_strategy(StrategySnapshot {
            id,
            name: label,
            kind: StrategyKind::Arbitrage,
            apy_pct: None,
            edge_bps: best.as_ref().map(|(edge, _, _)| *edge),
            capacity_usd: best
                .as_ref()
                .zip(sol_usd)
                .map(|((_, size, _), usd)| size * usd),
            status,
            inputs: json!({
                "sol_per_lst": rate,
                "best_pool": best.as_ref().map(|(_, _, pool)| pool.clone()),
                "size_sol": best.as_ref().map(|(_, size, _)| *size),
                "path_fee_pct": path_fee.map(|fee| fee * 100.0),
                "pools_quoted": quoters.len(),
            }),
            risks,
            updated_at_unix_ms: now,
        });
    }
    edges
}

/// One `loop:{LST}:{venue}:{market}` snapshot per lending market that takes the
/// LST as collateral against SOL. Entry and exit costs come from the venue book
/// at `loop_reference_sol`; without one the net APY stays unknown.
#[allow(clippy::too_many_arguments)]
fn publish_loops(
    config: &LstCarryConfig,
    lst: &LstRuntime,
    view: &LstView,
    books: &[VenueBook],
    lending: &[crate::lending::LendingMarket],
    sol_usd: Option<f64>,
    radar: &Radar,
    now: u64,
) {
    let Some(staking) = view.staking_apy else {
        return;
    };
    let mint = lst.mint.to_string();
    let book = lst_venues::book_for_size(books, config.loop_reference_sol);
    let entry = book
        .and_then(|b| b.enter.first())
        .map(|r| r.cost_bps / 10_000.0);
    let exit = book
        .and_then(|b| b.exit.iter().find(|r| r.route.wait_secs == 0.0))
        .map(|r| r.cost_bps / 10_000.0);
    for market in lending.iter().filter(|m| m.collateral_mint == mint) {
        let inputs = crate::lst_loop::LoopInputs {
            staking_apy: staking,
            collateral_supply_apy: market.collateral_supply_apy,
            sol_borrow_apy: market.sol_borrow_apy,
            max_ltv: market.max_ltv,
            liquidation_ltv: market.liquidation_ltv,
            ltv_fraction: config.loop_ltv_fraction,
            entry_cost: entry.unwrap_or(0.0),
            exit_cost: exit.unwrap_or(0.0),
            holding_days: config.holding_days,
            borrowable_sol: market.borrowable_sol,
        };
        let Some(result) = inputs.evaluate() else {
            continue;
        };
        let costs_known = entry.is_some() && exit.is_some();
        // Capacity: what the market lends before its rate steepens, when it says.
        let capacity_sol = market
            .borrowable_before_kink_sol
            .or(market.borrowable_sol)
            .map(|sol| sol / (result.leverage - 1.0));
        let status = loop_status(
            &lst.entry.name,
            market.sol_borrow_apy,
            &result,
            costs_known,
            config.holding_days,
        );
        let mut risks = vec![
            format!(
                "liquidation if the lender's {} / SOL price falls {:.2}% (oracle source {}; the lenders price these LSTs at the stake pool rate, so a DEX depeg alone does not move it)",
                lst.entry.name,
                result.depeg_buffer * 100.0,
                market.oracle
            ),
            "variable borrow rate: lending rates steepen sharply above ~90% SOL utilization".to_owned(),
            "stake pool risk: an impaired pool lowers the exchange rate the lender uses".to_owned(),
        ];
        if result.ltv_drift_per_year > 0.0 {
            risks.push(format!(
                "borrowing costs more than {} earns: LTV rises about {:.2} points a year toward liquidation",
                lst.entry.name,
                result.ltv_drift_per_year * 100.0
            ));
        }
        if market.borrowable_before_kink_sol == Some(0.0) {
            risks.push(
                "SOL reserve is already past its rate kink; new borrowing raises the rate"
                    .to_owned(),
            );
        }
        radar.set_strategy(StrategySnapshot {
            id: format!("loop:{}:{}:{}", lst.entry.name, market.venue, market.market),
            name: format!(
                "{} loop on {} ({})",
                lst.entry.name, market.venue, market.market_name
            ),
            kind: StrategyKind::Leverage,
            apy_pct: costs_known.then_some(result.net_apy * 100.0),
            edge_bps: None,
            capacity_usd: capacity_sol.zip(sol_usd).map(|(sol, usd)| sol * usd),
            status,
            inputs: json!({
                "venue": market.venue,
                "market": market.market,
                "loop": result,
                "staking_apy_pct": staking * 100.0,
                "sol_borrow_apy_pct": market.sol_borrow_apy * 100.0,
                "rate_basis": market.rate_basis,
                "max_ltv": market.max_ltv,
                "liquidation_ltv": market.liquidation_ltv,
                "ltv_fraction_of_max": config.loop_ltv_fraction,
                "entry_cost_bps": entry.map(|c| c * 10_000.0),
                "exit_cost_bps": exit.map(|c| c * 10_000.0),
                "cost_reference_sol": config.loop_reference_sol,
                "holding_days": config.holding_days,
                "borrowable_sol": market.borrowable_sol,
                "borrowable_before_kink_sol": market.borrowable_before_kink_sol,
                "sol_utilization": market.sol_utilization,
                "liquidation_penalty": market.liquidation_penalty,
                "capacity_sol": capacity_sol,
            }),
            risks,
            updated_at_unix_ms: now,
        });
    }
}

/// Why a loop does or does not beat holding the LST unlevered.
fn loop_status(
    lst: &str,
    borrow_apy: f64,
    result: &crate::lst_loop::LoopResult,
    costs_known: bool,
    holding_days: f64,
) -> String {
    if !costs_known {
        return "no venue book: entry/exit cost unknown".to_owned();
    }
    if borrow_apy >= result.beats_holding_below_borrow_apy {
        return format!(
            "loses to holding {lst}: SOL borrow {:.2}% costs more than {lst} earns ({:.2}%)",
            borrow_apy * 100.0,
            result.beats_holding_below_borrow_apy * 100.0
        );
    }
    if result.net_apy <= result.unlevered_apy {
        return format!(
            "beats holding {lst} before costs ({:.2}% vs {:.2}%), but entry and exit on {:.1}x the position over {holding_days:.0} days cost {:.2}% a year",
            result.gross_apy * 100.0,
            result.unlevered_apy * 100.0,
            result.leverage,
            result.cost_drag_apy * 100.0
        );
    }
    format!(
        "earns {:.2}% vs {:.2}% holding {lst}",
        result.net_apy * 100.0,
        result.unlevered_apy * 100.0
    )
}

/// The route size in lamports when an edge's estimated profit clears
/// `min_profit + tip`; the exact check happens when the route is built.
fn worth_building(edge_bps: f64, size_sol: f64, min_profit: u64, tip: u64) -> Option<u64> {
    let lamports = (size_sol * LAMPORTS_PER_SOL) as u64;
    let estimated_profit = edge_bps / 10_000.0 * lamports as f64;
    (estimated_profit > min_profit.saturating_add(tip) as f64).then_some(lamports)
}

/// The dry-run executor's queue and its route policy.
struct LstExec {
    queue: tokio::sync::mpsc::Sender<crate::sol_dry_run::ExecCandidate>,
    simulate_as: String,
    min_profit: u64,
    tip: u64,
}

/// Builds and queues the exact transaction for every atomic edge whose
/// estimated profit clears `min_profit + tip`. Building fetches the stake pool
/// and DEX state again, so it runs off the tick.
fn queue_dry_runs(
    config: &LstCarryConfig,
    rpc: &RpcClient,
    http: &reqwest::Client,
    exec: &LstExec,
    name: &str,
    edges: &AtomicEdges,
) {
    for (direction, edge_bps, size_sol, pool) in edges {
        let Some(lamports) = worth_building(*edge_bps, *size_sol, exec.min_profit, exec.tip) else {
            continue;
        };
        let (config, rpc, http) = (config.clone(), rpc.clone(), http.clone());
        let (queue, simulate_as) = (exec.queue.clone(), exec.simulate_as.clone());
        let (name, pool, direction) = (name.to_owned(), pool.clone(), *direction);
        let (min_profit, tip) = (exec.min_profit, exec.tip);
        tokio::spawn(async move {
            let candidate = crate::lst_exec::candidate(
                &config,
                &rpc,
                &http,
                &name,
                direction,
                &pool,
                lamports,
                min_profit,
                tip,
                &simulate_as,
            )
            .await;
            match candidate {
                Ok(Some(candidate)) => {
                    let _ = queue.try_send(candidate);
                }
                Ok(None) => {}
                Err(error) => eprintln!("LST dry run {name} {direction:?}: {error:#}"),
            }
        });
    }
}

/// The carry on every venue with a funding rate, best first: where to short,
/// and how much the next-best venue would give up.
fn hedge_venues(config: &LstCarryConfig, staking_apy: f64, funding: &[Funding]) -> Vec<Value> {
    let mut rows: Vec<(f64, &Funding)> = funding
        .iter()
        .map(|f| {
            let net = DeltaNeutral {
                staking_apy,
                short_funding_apy: f.short_apy,
                perp_leverage: config.perp_leverage,
                round_trip_cost: config.round_trip_cost_bps / 10_000.0,
                holding_days: config.holding_days,
            }
            .net_apy();
            (net, f)
        })
        .collect();
    rows.sort_by(|a, b| b.0.total_cmp(&a.0));
    rows.into_iter()
        .map(|(net, f)| {
            json!({
                "venue": f.venue,
                "short_funding_apy_pct": f.short_apy * 100.0,
                "net_apy_pct": net * 100.0,
            })
        })
        .collect()
}

/// What the LST dry runs need for one SPL LST: its stake pool route and DEX pools.
pub(crate) struct RouteContext {
    pub lst_mint: Pubkey,
    pub wsol_mint: Pubkey,
    pub pool: crate::lst_exec::PoolRoute,
    pub quoters: Vec<Box<dyn PoolQuoter>>,
}

/// Loads `name`'s stake pool (and its owner program and reserve) and DEX pools.
/// Fails when the pool has not been updated this epoch, since the stake pool
/// program refuses SOL deposits and withdrawals until it is.
pub(crate) async fn route_context(
    config: &LstCarryConfig,
    name: &str,
    rpc: &RpcClient,
    http: &reqwest::Client,
) -> Result<RouteContext> {
    let entry = config
        .lsts
        .iter()
        .find(|entry| entry.name.eq_ignore_ascii_case(name))
        .with_context(|| format!("no LST named {name} in lst_carry.lsts"))?;
    ensure!(
        entry.kind == LstKind::Spl,
        "{name} is not an SPL stake pool LST"
    );
    let pool_key = Pubkey::from_str(&entry.stake_pool)?;
    let batch = rpc
        .get_multiple_accounts(&[pool_key, sysvar::clock::ID], None)
        .await?;
    let account = batch.accounts[0]
        .as_ref()
        .context("stake pool account not found")?;
    let state = decode_stake_pool(&account.data)?;
    let clock = batch.accounts[1].as_ref().context("Clock sysvar")?;
    let epoch = u64::from_le_bytes(clock.data.get(16..24).context("Clock layout")?.try_into()?);
    ensure!(
        state.last_update_epoch >= epoch,
        "{name}'s stake pool was last updated in epoch {} (now {epoch}); deposits and withdrawals fail until it is updated",
        state.last_update_epoch
    );
    let reserve = rpc
        .get_multiple_accounts(&[state.reserve_stake], None)
        .await?;
    let reserve = reserve.accounts[0]
        .as_ref()
        .context("reserve stake account not found")?;
    // Rent exemption: (128 + data bytes) × 3,480 lamports per byte-year × 2 years.
    let reserve_rent = (128 + reserve.data.len() as u64) * 3_480 * 2;
    let pool = crate::lst_exec::PoolRoute::new(
        pool_key,
        account.owner,
        state,
        reserve.lamports,
        reserve_rent,
    )?;
    let mut pair = PairRuntime::new(AtomicPairConfig {
        name: entry.name.clone(),
        base_mint: entry.mint.clone(),
        quote_mint: WSOL.to_owned(),
        base_decimals: 9,
        quote_decimals: 9,
        min_quote_in: "1".to_owned(),
        max_quote_in: "10000".to_owned(),
        grid_points: 24,
        pools: Vec::new(),
        venues: config.venues.clone(),
    })?;
    pair.discover(http, &config.jupiter_url).await;
    let mut quoters: Vec<Box<dyn PoolQuoter>> = Vec::new();
    for (venue, address) in pair.pools() {
        if let Ok(quoter) = load_pool(rpc, *venue, *address, pair.pair()).await {
            quoters.push(quoter);
        }
    }
    ensure!(
        !quoters.is_empty(),
        "no DEX pool found for {name} on the configured venues"
    );
    Ok(RouteContext {
        lst_mint: Pubkey::from_str(&entry.mint)?,
        wsol_mint: Pubkey::from_str(WSOL)?,
        pool,
        quoters,
    })
}

/// Hyperliquid SOL perp: (hourly funding rate, mark price), if listed.
async fn hyperliquid_sol(
    http: &reqwest::Client,
    info_url: &str,
) -> Option<(Option<f64>, Option<f64>)> {
    let value: Value = http
        .post(info_url)
        .json(&json!({"type": "metaAndAssetCtxs"}))
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?
        .json()
        .await
        .ok()?;
    let index = value[0]["universe"]
        .as_array()?
        .iter()
        .position(|asset| asset["name"] == "SOL")?;
    let context = &value[1][index];
    let parse = |key: &str| context[key].as_str().and_then(|v| v.parse::<f64>().ok());
    Some((parse("funding"), parse("markPx")))
}

/// Best edge (bps of SOL in) over every size × pool, as (edge, size, pool).
/// `sol_back` returns the SOL value a route yields for `sol_in` lamports.
fn best_edge(
    quoters: &[Box<dyn PoolQuoter>],
    sizes_sol: &[f64],
    sol_back: impl Fn(&dyn PoolQuoter, u64) -> Option<f64>,
) -> Option<(f64, f64, String)> {
    sizes_sol
        .iter()
        .flat_map(|size| quoters.iter().map(move |quoter| (*size, quoter)))
        .filter_map(|(size, quoter)| {
            let sol_in = (size * LAMPORTS_PER_SOL) as u64;
            let back = sol_back(quoter.as_ref(), sol_in)?;
            Some((
                (back / sol_in as f64 - 1.0) * 10_000.0,
                size,
                quoter.pool_address(),
            ))
        })
        .max_by(|a, b| a.0.total_cmp(&b.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_lending_refresh_withdraws_previous_market_terms() {
        let radar = Radar::new(8, None, false);
        let mut lending = vec!["old-market"];
        refresh_lending(&mut lending, Vec::new(), &radar);
        assert!(
            lending.is_empty(),
            "failed refresh must not republish old lending terms"
        );
    }

    #[test]
    fn partial_lending_refresh_withdraws_previous_loop_estimates() {
        let radar = Radar::new(8, None, false);
        radar.set_strategy(StrategySnapshot {
            id: "loop:jito:kamino:missing".to_owned(),
            name: "old loop".to_owned(),
            kind: StrategyKind::Leverage,
            apy_pct: Some(10.0),
            edge_bps: None,
            capacity_usd: Some(100.0),
            status: "ready".to_owned(),
            inputs: json!({}),
            risks: Vec::new(),
            updated_at_unix_ms: 1,
        });
        let mut lending = vec!["missing", "retained"];
        refresh_lending(&mut lending, vec!["retained"], &radar);
        assert_eq!(lending, ["retained"]);
        assert!(
            radar.strategies().is_empty(),
            "old estimates must be withdrawn before recomputation"
        );
    }

    #[test]
    fn sanctum_lsts_auto_load_and_preserve_configured_non_spl_entries() {
        let existing = LstEntry {
            name: "mSOL".to_owned(),
            mint: "existing-mint".to_owned(),
            stake_pool: "existing-pool".to_owned(),
            kind: LstKind::Marinade,
        };
        let listed = [
            crate::stake_pools::ListedLst {
                symbol: "duplicate-by-mint".to_owned(),
                mint: Pubkey::new_unique(),
                program: crate::stake_pools::SPL_STAKE_POOL,
                pool: Pubkey::new_unique(),
                validator_list: Pubkey::new_unique(),
            },
            crate::stake_pools::ListedLst {
                symbol: "duplicate-by-pool".to_owned(),
                mint: Pubkey::new_unique(),
                program: crate::stake_pools::SPL_STAKE_POOL,
                pool: Pubkey::new_unique(),
                validator_list: Pubkey::new_unique(),
            },
            crate::stake_pools::ListedLst {
                symbol: "JitoSOL".to_owned(),
                mint: Pubkey::new_unique(),
                program: crate::stake_pools::SPL_STAKE_POOL,
                pool: Pubkey::new_unique(),
                validator_list: Pubkey::new_unique(),
            },
        ];
        let configured = [
            existing.clone(),
            LstEntry {
                name: "configured".to_owned(),
                mint: listed[0].mint.to_string(),
                stake_pool: "configured-pool".to_owned(),
                kind: LstKind::Spl,
            },
            LstEntry {
                name: "pool-configured".to_owned(),
                mint: "pool-configured-mint".to_owned(),
                stake_pool: listed[1].pool.to_string(),
                kind: LstKind::Spl,
            },
        ];

        let merged = merge_sanctum_lsts(&configured, &listed);

        assert_eq!(merged.len(), 4, "known mints and pools are not added twice");
        assert_eq!(merged[0].kind, LstKind::Marinade);
        assert_eq!(merged[0].name, existing.name);
        assert_eq!(merged[3].name, "JitoSOL");
        assert_eq!(merged[3].mint, listed[2].mint.to_string());
        assert_eq!(merged[3].stake_pool, listed[2].pool.to_string());
        assert_eq!(merged[3].kind, LstKind::Spl);
    }

    fn fee(denominator: u64, numerator: u64) -> Vec<u8> {
        [denominator.to_le_bytes(), numerator.to_le_bytes()].concat()
    }

    /// A StakePool with every Option/FutureEpoch None, laid out per state.rs.
    fn pool_bytes(sol_deposit_authority: Option<[u8; 32]>) -> Vec<u8> {
        let mut data = vec![1_u8];
        data.extend([0_u8; 32 * 3 + 1 + 32 * 2]);
        data.extend([7_u8; 32]); // pool_mint
        data.extend([0_u8; 64]);
        data.extend(1_304_000_000_u64.to_le_bytes()); // total_lamports
        data.extend(1_000_000_000_u64.to_le_bytes()); // pool_token_supply
        data.extend(1046_u64.to_le_bytes()); // last_update_epoch
        data.extend([0_u8; 48]); // lockup
        data.extend(fee(100, 4)); // epoch_fee 4%
        data.push(0); // next_epoch_fee None
        data.extend([0, 0]); // preferred deposit / withdraw None
        data.extend(fee(1000, 0)); // stake_deposit_fee
        data.extend(fee(1000, 1)); // stake_withdrawal_fee 0.1%
        data.push(0); // next_stake_withdrawal_fee None
        data.push(0); // stake_referral_fee
        match sol_deposit_authority {
            None => data.push(0),
            Some(key) => {
                data.push(1);
                data.extend(key);
            }
        }
        data.extend(fee(1000, 0)); // sol_deposit_fee
        data.push(0); // sol_referral_fee
        data.push(0); // sol_withdraw_authority None
        data.extend(fee(1000, 1)); // sol_withdrawal_fee
        data.push(0); // next_sol_withdrawal_fee None
        data.extend(1_000_000_000_u64.to_le_bytes()); // last_epoch_pool_token_supply
        data.extend(1_303_774_000_u64.to_le_bytes()); // last_epoch_total_lamports
        data
    }

    #[test]
    fn all_none_offsets_match_the_verified_live_layout() {
        let data = pool_bytes(None);
        // Offsets confirmed on 7 live pools: sol_deposit_fee 384, last_epoch_* 419/427, end 435.
        assert_eq!(data.len(), 435);
        assert_eq!(&data[384..400], fee(1000, 0).as_slice());
        let pool = decode_stake_pool(&data).unwrap();
        assert_eq!(pool.total_lamports, 1_304_000_000);
        assert_eq!(pool.stake_withdrawal_fee.rate(), 0.001);
        assert_eq!(pool.last_epoch_total_lamports, 1_303_774_000);
        assert_eq!(pool.sol_deposit_authority, None);
    }

    #[test]
    fn a_present_option_shifts_every_later_field() {
        let pool = decode_stake_pool(&pool_bytes(Some([9; 32]))).unwrap();
        assert_eq!(
            pool.sol_deposit_authority,
            Some(Pubkey::new_from_array([9; 32]))
        );
        assert_eq!(
            pool.sol_withdrawal_fee.rate(),
            0.001,
            "fields after the Option still decode"
        );
        assert_eq!(pool.last_epoch_pool_token_supply, 1_000_000_000);
    }

    #[test]
    fn apy_compounds_last_epoch_growth_over_the_measured_epochs() {
        let pool = decode_stake_pool(&pool_bytes(None)).unwrap();
        // Growth 1.304/1.303774 per epoch over 272.9 epochs/yr ≈ 4.84% (JitoSOL-like).
        let apy = pool.apy(272.9).unwrap();
        assert!((apy - 0.0484).abs() < 0.0006, "got {apy}");
    }

    #[test]
    fn premium_and_discount_have_opposite_signs_when_the_dex_trades_rich() {
        use crate::atomic::tests::TestCpPool;
        // Deep pool pricing 1 LST at 1.31 SOL; redemption value is 1.30 SOL; 0.01% fee.
        let pools: Vec<Box<dyn PoolQuoter>> = vec![Box::new(TestCpPool {
            base_reserve: 1_000_000 * 1_000_000_000,
            quote_reserve: 1_310_000 * 1_000_000_000,
            fee_ppm: 100,
        })];
        let rate = 1.30;
        let premium = best_edge(&pools, &[10.0], |quoter, sol_in| {
            let minted = (sol_in as f64 / rate) as u64;
            quoter.quote_exact_in(true, minted).map(|out| out as f64)
        })
        .unwrap();
        let discount = best_edge(&pools, &[10.0], |quoter, sol_in| {
            quoter
                .quote_exact_in(false, sol_in)
                .map(|lst| lst as f64 * rate * 0.999)
        })
        .unwrap();
        // Mint at 1.30, sell at ~1.31 → about +76 bps less the 1 bp pool fee.
        assert!((premium.0 - 75.9).abs() < 1.0, "premium {premium:?}");
        assert!(
            discount.0 < -80.0,
            "buying rich and redeeming loses: {discount:?}"
        );
    }

    #[test]
    fn marinade_rate_uses_the_exact_accounting_formula() {
        // Live values at slot 451956653 (mSOL state).
        let mut data = vec![0_u8; 700];
        let mut put = |offset: usize, value: u64| {
            data[offset..offset + 8].copy_from_slice(&value.to_le_bytes())
        };
        put(376, 2_250_181_935_021_553); // total_active_balance
        put(226, 0); // delayed_unstake_cooling_down
        put(568, 14_781_879_634_156); // emergency_cooling_down
        put(496, 36_860_507_620_867); // available_reserve_balance
        put(528, 29_642_358_532_940); // circulating_ticket_balance
        put(504, 1_612_102_240_775_442); // msol_supply
        data[609..613].copy_from_slice(&2000_u32.to_le_bytes()); // delayed unstake 0.2%
        data[638] = 2; // delinquent upgrader Done
        data[639..643].copy_from_slice(&0_u32.to_le_bytes());
        let state = decode_marinade(&data).unwrap();
        let rate = state.virtual_staked_lamports as f64 / state.msol_supply as f64;
        assert!((rate - 1.409_452_766_873_326_3).abs() < 1e-15, "got {rate}");
        assert_eq!(state.delayed_unstake_fee, 0.002);
        assert_eq!(state.deposit_sol_fee, Some(0.0));
        data[638] = 1; // upgrader not Done: the deposit fee offset is not trustworthy
        assert_eq!(decode_marinade(&data).unwrap().deposit_sol_fee, None);
    }

    #[test]
    fn infinity_value_excludes_withheld_yield_and_protocol_fees() {
        // Live values at slot 451956653 (INF PoolState v2).
        let mut data = vec![0_u8; 240];
        data[0..8].copy_from_slice(&1_950_183_050_852_859_u64.to_le_bytes());
        data[12] = 2;
        data[216..224].copy_from_slice(&311_596_393_041_u64.to_le_bytes());
        data[224..232].copy_from_slice(&6_157_511_435_u64.to_le_bytes());
        let state = decode_infinity(&data).unwrap();
        let rate = state.lp_sol_value as f64 / 1_341_411_071_620_245.0;
        assert!((rate - 1.453_592_666_857_301_8).abs() < 1e-12, "got {rate}");
        data[12] = 1;
        assert!(decode_infinity(&data).is_err(), "v1 layout must be refused");
    }

    #[test]
    fn hedge_venues_rank_every_funding_source_by_net_carry() {
        let config = LstCarryConfig::default();
        let funding = [
            Funding {
                short_apy: 0.03,
                venue: "hyperliquid",
            },
            Funding {
                short_apy: 0.085,
                venue: "backpack",
            },
            Funding {
                short_apy: -0.02,
                venue: "shorts_pay",
            },
        ];
        let rows = hedge_venues(&config, 0.048, &funding);
        let venues: Vec<_> = rows.iter().map(|r| r["venue"].as_str().unwrap()).collect();
        assert_eq!(venues, ["backpack", "hyperliquid", "shorts_pay"]);
        let net = |i: usize| rows[i]["net_apy_pct"].as_f64().unwrap();
        assert!(net(0) > net(1) && net(1) > net(2));
        // Same formula as the headline APY.
        let headline = DeltaNeutral {
            staking_apy: 0.048,
            short_funding_apy: 0.085,
            perp_leverage: config.perp_leverage,
            round_trip_cost: config.round_trip_cost_bps / 10_000.0,
            holding_days: config.holding_days,
        }
        .net_apy();
        assert!((net(0) - headline * 100.0).abs() < 1e-9);
        assert!((rows[0]["short_funding_apy_pct"].as_f64().unwrap() - 8.5).abs() < 1e-9);
    }

    #[test]
    fn loop_status_separates_expensive_borrowing_from_costs_and_wins() {
        let base = crate::lst_loop::LoopInputs {
            staking_apy: 0.0542,
            collateral_supply_apy: 0.0,
            sol_borrow_apy: 0.0539,
            max_ltv: 0.94,
            liquidation_ltv: 0.95,
            ltv_fraction: 0.9,
            entry_cost: 0.0,
            exit_cost: 0.00045,
            holding_days: 30.0,
            borrowable_sol: None,
        };
        // Live JupSOL/JupLend 2026-10-01: borrow below break-even, costs eat the gain over 30 days.
        let costly = base.clone().evaluate().unwrap();
        let text = loop_status("JupSOL", 0.0539, &costly, true, 30.0);
        assert!(
            text.starts_with("beats holding JupSOL before costs"),
            "{text}"
        );
        // Today the gain over holding is only ~0.17 points before costs, so even a year's hold
        // does not earn it back; a cheaper borrow does.
        let cheap = crate::lst_loop::LoopInputs {
            holding_days: 365.0,
            sol_borrow_apy: 0.04,
            ..base.clone()
        }
        .evaluate()
        .unwrap();
        assert!(loop_status("JupSOL", 0.04, &cheap, true, 365.0).starts_with("earns"));
        let dear = crate::lst_loop::LoopInputs {
            sol_borrow_apy: 0.079,
            ..base
        }
        .evaluate()
        .unwrap();
        assert!(loop_status("JupSOL", 0.079, &dear, true, 30.0).starts_with(
            "loses to holding JupSOL: SOL borrow 7.90% costs more than JupSOL earns (5.42%)"
        ));
        // Live JitoSOL/JupLend 2026-10-01: SOL at 5.39% against JitoSOL's 4.84% loses to
        // holding, even though the loop's yield is still positive (it was mislabelled once).
        let jito = crate::lst_loop::LoopInputs {
            staking_apy: 0.0484,
            sol_borrow_apy: 0.0539,
            ..base.clone()
        }
        .evaluate()
        .unwrap();
        assert!(jito.gross_apy > 0.0);
        assert!(
            loop_status("JitoSOL", 0.0539, &jito, true, 30.0).starts_with(
                "loses to holding JitoSOL: SOL borrow 5.39% costs more than JitoSOL earns (4.84%)"
            )
        );
        assert_eq!(
            loop_status("JupSOL", 0.05, &cheap, false, 30.0),
            "no venue book: entry/exit cost unknown"
        );
    }

    #[test]
    fn only_edges_that_clear_profit_plus_tip_are_built() {
        // 10 SOL at +1 bp = 1,000,000 lamports estimated.
        assert_eq!(
            worth_building(1.0, 10.0, 900_000, 50_000),
            Some(10_000_000_000)
        );
        assert_eq!(
            worth_building(1.0, 10.0, 950_000, 50_000),
            None,
            "exactly at the floor is not enough"
        );
        assert_eq!(
            worth_building(-5.0, 100.0, 1, 0),
            None,
            "losing edges never build"
        );
    }

    #[test]
    fn route_accounts_decode_at_their_documented_offsets() {
        let mut data = pool_bytes(None);
        data[97] = 254; // stake_withdraw_bump_seed
        for (offset, byte) in [(130, 0xa1_u8), (194, 0xa2), (226, 0xa3)] {
            data[offset..offset + 32].fill(byte);
        }
        let pool = decode_stake_pool(&data).unwrap();
        assert_eq!(pool.withdraw_bump, 254);
        assert_eq!(pool.reserve_stake, Pubkey::new_from_array([0xa1; 32]));
        assert_eq!(pool.manager_fee_account, Pubkey::new_from_array([0xa2; 32]));
        assert_eq!(pool.token_program_id, Pubkey::new_from_array([0xa3; 32]));
        assert_eq!(
            (pool.sol_referral_fee, pool.sol_withdraw_authority),
            (0, None)
        );
    }

    #[test]
    fn observed_apy_needs_two_epochs() {
        assert_eq!(observed_apy((1046, 1.0), (1046, 1.1), 273.0), None);
        let apy = observed_apy((1046, 1.0), (1047, 1.000_173_24), 273.0).unwrap();
        assert!(
            (apy - 0.0484).abs() < 0.0005,
            "one epoch of JitoSOL-like growth ≈ 4.84%: {apy}"
        );
        let two = observed_apy((1045, 1.0), (1047, 1.000_173_24_f64.powi(2)), 273.0).unwrap();
        assert!(
            (two - apy).abs() < 1e-9,
            "growth over two epochs annualises the same"
        );
    }

    #[test]
    fn epoch_length_comes_from_clock_and_schedule() {
        let mut clock = Vec::new();
        clock.extend((432_000_u64 * 1046 + 216_000).to_le_bytes()); // slot, halfway through epoch 1046
        clock.extend(1_000_000_i64.to_le_bytes()); // epoch start
        clock.extend(1046_u64.to_le_bytes());
        clock.extend(1047_u64.to_le_bytes());
        clock.extend((1_000_000 + 57_888_i64).to_le_bytes()); // 216,000 slots × 0.268 s
        let mut schedule = Vec::new();
        schedule.extend(432_000_u64.to_le_bytes());
        schedule.extend(432_000_u64.to_le_bytes());
        schedule.push(0);
        schedule.extend(0_u64.to_le_bytes());
        schedule.extend(0_u64.to_le_bytes());
        let (epoch, per_year) = epochs_per_year(&clock, &schedule).unwrap();
        assert_eq!(epoch, 1046);
        assert!(
            (per_year - SECONDS_PER_YEAR / (0.268 * 432_000.0)).abs() < 0.01,
            "got {per_year}"
        );
    }
}
