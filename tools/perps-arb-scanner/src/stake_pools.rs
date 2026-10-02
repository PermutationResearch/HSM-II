//! SPL stake pools beyond their exchange rate: Sanctum's LST registry, each
//! pool's validator list (where it delegates), and the `DepositStake` route that
//! turns a native stake account into the LST.
//!
//! Layouts follow solana-program/stake-pool `state.rs`:
//! - `ValidatorList`: `account_type: u8` (2), `max_validators: u32`, then a Borsh
//!   `Vec<ValidatorStakeInfo>` (u32 length + 73-byte entries: active and
//!   transient lamports, last update epoch, transient seed suffix, unused u32,
//!   validator seed suffix u32, status u8, vote account).
//! - `DepositStake` (`process_deposit_stake`): the stake account's delegated
//!   stake mints at the pool rate less `stake_deposit_fee`; its remaining
//!   lamports (rent) mint less `sol_deposit_fee`; `stake_referral_fee` percent of
//!   the total fee goes to the referrer. The validator must be `Active` in the
//!   list, and the pool must use its default deposit authority (PDA
//!   `[pool, "deposit"]`); a custom authority must co-sign, so the public cannot
//!   deposit.

use crate::{
    lst_carry::{Fee, StakePool},
    meteora::RpcClient,
    radar::{now_unix_ms, Radar},
};
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use solana_sdk::{pubkey, pubkey::Pubkey, sysvar};
use std::{str::FromStr, sync::Arc, time::Duration};

pub const SPL_STAKE_POOL: Pubkey = pubkey!("SPoo1Ku8WFXoNDMHPsrGSTSG1Y47rzgn41SLUNakuHy");
pub const SANCTUM_SPL: Pubkey = pubkey!("SP12tWFxD9oJsVWNavTTBZvMbA6gkAmxtVgxdqvyvhY");
pub const SANCTUM_SPL_MULTI: Pubkey = pubkey!("SPMBzsVUuoHA4Jm6KunbsotaahvVikZs1JyTW6iJvbn");
pub const SANCTUM_LST_LIST_URL: &str =
    "https://raw.githubusercontent.com/igneous-labs/sanctum-lst-list/master/sanctum-lst-list.toml";
/// Rent-exempt minimum of a 200-byte stake account: (128 + 200) × 3,480 × 2.
pub const STAKE_ACCOUNT_RENT: u64 = 2_282_880;
const ENTRY_LEN: usize = 73;

/// One SPL-stake-pool LST from Sanctum's list.
#[derive(Debug, Clone, PartialEq)]
pub struct ListedLst {
    pub symbol: String,
    pub mint: Pubkey,
    pub program: Pubkey,
    pub pool: Pubkey,
    pub validator_list: Pubkey,
}

#[derive(Deserialize)]
struct ListFile {
    sanctum_lst_list: Vec<ListEntry>,
}

#[derive(Deserialize)]
struct ListEntry {
    mint: String,
    symbol: String,
    pool: ListPool,
}

#[derive(Deserialize)]
struct ListPool {
    program: String,
    pool: Option<String>,
    validator_list: Option<String>,
}

/// The SPL-stake-pool entries of `sanctum-lst-list.toml`; other pool kinds
/// (Marinade, Lido, the reserve pool) are skipped.
pub fn parse_sanctum_list(text: &str) -> Result<Vec<ListedLst>> {
    let file: ListFile = toml::from_str(text).context("parsing sanctum-lst-list.toml")?;
    Ok(file
        .sanctum_lst_list
        .into_iter()
        .filter_map(|entry| {
            let program = match entry.pool.program.as_str() {
                "Spl" => SPL_STAKE_POOL,
                "SanctumSpl" => SANCTUM_SPL,
                "SanctumSplMulti" => SANCTUM_SPL_MULTI,
                _ => return None,
            };
            Some(ListedLst {
                symbol: entry.symbol,
                mint: Pubkey::from_str(&entry.mint).ok()?,
                program,
                pool: Pubkey::from_str(entry.pool.pool.as_deref()?).ok()?,
                validator_list: Pubkey::from_str(entry.pool.validator_list.as_deref()?).ok()?,
            })
        })
        .collect())
}

/// Fetches the current public SPL stake-pool entries from Sanctum's registry.
pub async fn fetch_sanctum_list(http: &reqwest::Client) -> Result<Vec<ListedLst>> {
    let text = http
        .get(SANCTUM_LST_LIST_URL)
        .send()
        .await
        .context("requesting Sanctum's LST list")?
        .error_for_status()
        .context("Sanctum's LST list returned an HTTP error")?
        .text()
        .await
        .context("reading Sanctum's LST list")?;
    let listed = parse_sanctum_list(&text)?;
    ensure!(
        !listed.is_empty(),
        "Sanctum's LST list contains no supported SPL stake pools"
    );
    Ok(listed)
}

/// Loads each listed pool and validator list, rejecting mismatched owners or
/// links before publishing a profile. RPC requests stay within Solana's
/// 100-account batch limit.
pub async fn refresh_profiles(rpc: &RpcClient, listed: &[ListedLst]) -> Result<Vec<PoolProfile>> {
    ensure!(!listed.is_empty(), "no Sanctum SPL pools to refresh");

    let clock = rpc
        .get_multiple_accounts(&[sysvar::clock::ID], None)
        .await?
        .accounts
        .into_iter()
        .next()
        .flatten()
        .context("Clock sysvar account is unavailable")?;
    ensure!(
        clock.owner == sysvar::ID,
        "Clock account has an unexpected owner"
    );
    let current_epoch = u64::from_le_bytes(
        clock
            .data
            .get(16..24)
            .context("Clock sysvar data is truncated")?
            .try_into()?,
    );

    let mut pools = Vec::new();
    for chunk in listed.chunks(100) {
        let keys: Vec<_> = chunk.iter().map(|lst| lst.pool).collect();
        let batch = rpc
            .get_multiple_accounts(&keys, None)
            .await
            .context("reading Sanctum stake-pool accounts")?;
        for (lst, account) in chunk.iter().zip(batch.accounts) {
            let Some(account) = account else { continue };
            if account.owner != lst.program {
                continue;
            }
            let Ok(state) = crate::lst_carry::decode_stake_pool(&account.data) else {
                continue;
            };
            if state.pool_mint != lst.mint || state.validator_list != lst.validator_list {
                continue;
            }
            pools.push((lst.clone(), state));
        }
    }
    ensure!(
        !pools.is_empty(),
        "none of Sanctum's listed SPL stake-pool accounts matched their on-chain owners and mints"
    );

    let mut profiles = Vec::with_capacity(pools.len());
    for chunk in pools.chunks(100) {
        let keys: Vec<_> = chunk.iter().map(|(lst, _)| lst.validator_list).collect();
        let batch = rpc
            .get_multiple_accounts(&keys, None)
            .await
            .context("reading Sanctum validator-list accounts")?;
        for ((lst, state), account) in chunk.iter().zip(batch.accounts) {
            let Some(account) = account else { continue };
            if account.owner != lst.program {
                continue;
            }
            let Ok(validators) = decode_validator_list(&account.data) else {
                continue;
            };
            let accepts_stake_from = validators
                .iter()
                .filter(|validator| validator.status == ValidatorStatus::Active)
                .map(|validator| validator.vote.to_string())
                .collect();
            profiles.push(PoolProfile {
                lst: lst.symbol.clone(),
                mint: lst.mint.to_string(),
                program: lst.program.to_string(),
                pool: lst.pool.to_string(),
                tvl_sol: state.total_lamports as f64 / 1e9,
                last_update_epoch: state.last_update_epoch,
                current_epoch,
                deposit: DepositTerms::new(&lst.pool, &lst.program, state),
                delegation: serde_json::to_value(delegation(&validators, 10))?,
                accepts_stake_from,
                updated_at_unix_ms: now_unix_ms(),
            });
        }
    }
    ensure!(
        !profiles.is_empty(),
        "none of Sanctum's validator lists matched their on-chain owners and layouts"
    );
    Ok(profiles)
}

/// Refreshes profiles periodically, retaining the last good snapshot on any
/// failed registry or RPC read.
pub async fn refresh_loop(
    rpc: RpcClient,
    http: reqwest::Client,
    radar: Arc<Radar>,
    mut listed: Vec<ListedLst>,
) {
    loop {
        let list_error = match fetch_sanctum_list(&http).await {
            Ok(current) => {
                listed = current;
                None
            }
            Err(error) => Some(format!("Sanctum list is stale: {error:#}")),
        };
        match refresh_profiles(&rpc, &listed).await {
            Ok(profiles) => {
                let count = profiles.len();
                radar.replace_datasets(
                    "lst_pool:",
                    profiles.into_iter().map(|profile| {
                        let key = format!("lst_pool:{}", profile.lst);
                        let value =
                            serde_json::to_value(profile).expect("PoolProfile always serializes");
                        (key, value)
                    }),
                );
                radar.set_health(
                    "stake pool profiles",
                    list_error.is_none(),
                    format!(
                        "{count} Sanctum SPL pools refreshed{}",
                        list_error
                            .as_deref()
                            .map(|error| format!("; {error}"))
                            .unwrap_or_default()
                    ),
                );
            }
            Err(error) => radar.set_health(
                "stake pool profiles",
                false,
                format!("refresh failed; keeping last good profiles: {error:#}"),
            ),
        }
        tokio::time::sleep(Duration::from_secs(300)).await;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ValidatorStatus {
    Active,
    DeactivatingTransient,
    ReadyForRemoval,
    DeactivatingValidator,
    DeactivatingAll,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ValidatorEntry {
    #[serde(serialize_with = "as_string")]
    pub vote: Pubkey,
    pub active_lamports: u64,
    pub transient_lamports: u64,
    pub status: ValidatorStatus,
}

fn as_string<S: serde::Serializer>(key: &Pubkey, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&key.to_string())
}

pub fn decode_validator_list(data: &[u8]) -> Result<Vec<ValidatorEntry>> {
    ensure!(data.len() >= 9, "validator list too short");
    ensure!(
        data[0] == 2,
        "account is not a ValidatorList (type {})",
        data[0]
    );
    let count = u32::from_le_bytes(data[5..9].try_into()?) as usize;
    let body = &data[9..];
    let required = count
        .checked_mul(ENTRY_LEN)
        .context("validator-list entry count overflows address space")?;
    ensure!(
        body.len() >= required,
        "validator list holds {count} entries but only {} bytes",
        body.len()
    );
    body.chunks_exact(ENTRY_LEN)
        .take(count)
        .map(|entry| {
            let u64_at =
                |at: usize| u64::from_le_bytes(entry[at..at + 8].try_into().expect("8 bytes"));
            let status = match entry[40] {
                0 => ValidatorStatus::Active,
                1 => ValidatorStatus::DeactivatingTransient,
                2 => ValidatorStatus::ReadyForRemoval,
                3 => ValidatorStatus::DeactivatingValidator,
                4 => ValidatorStatus::DeactivatingAll,
                other => bail!("unknown validator status {other}"),
            };
            Ok(ValidatorEntry {
                active_lamports: u64_at(0),
                transient_lamports: u64_at(8),
                status,
                vote: Pubkey::new_from_array(entry[41..73].try_into()?),
            })
        })
        .collect()
}

/// Where an LST's stake sits.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Delegation {
    pub validators: usize,
    pub active_validators: usize,
    pub delegated_sol: f64,
    /// Share of delegated stake on the largest validator, and on the largest ten.
    pub top1_share: f64,
    pub top10_share: f64,
    /// Herfindahl index of stake shares: 1 = one validator, 1/n = perfectly even.
    pub hhi: f64,
    /// Smallest number of validators holding more than a third of the stake.
    pub validators_for_one_third: usize,
    /// Largest validators first, as (vote account, share).
    pub top: Vec<(String, f64)>,
}

pub fn delegation(entries: &[ValidatorEntry], top_n: usize) -> Delegation {
    let mut stakes: Vec<(&ValidatorEntry, u64)> = entries
        .iter()
        .map(|e| (e, e.active_lamports.saturating_add(e.transient_lamports)))
        .collect();
    stakes.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.vote.cmp(&b.0.vote)));
    let total: u64 = stakes.iter().map(|(_, lamports)| lamports).sum();
    let share = |lamports: u64| {
        if total == 0 {
            0.0
        } else {
            lamports as f64 / total as f64
        }
    };
    let mut cumulative = 0.0;
    let mut validators_for_one_third = 0;
    for (_, lamports) in &stakes {
        if cumulative > 1.0 / 3.0 {
            break;
        }
        cumulative += share(*lamports);
        validators_for_one_third += 1;
    }
    Delegation {
        validators: entries.len(),
        active_validators: entries
            .iter()
            .filter(|e| e.status == ValidatorStatus::Active)
            .count(),
        delegated_sol: total as f64 / 1e9,
        top1_share: stakes.first().map_or(0.0, |(_, l)| share(*l)),
        top10_share: stakes.iter().take(10).map(|(_, l)| share(*l)).sum(),
        hhi: stakes.iter().map(|(_, l)| share(*l).powi(2)).sum(),
        validators_for_one_third: if total == 0 {
            0
        } else {
            validators_for_one_third
        },
        top: stakes
            .iter()
            .take(top_n)
            .map(|(e, l)| (e.vote.to_string(), share(*l)))
            .collect(),
    }
}

/// `true` when anyone may `DepositStake` (the pool uses its default deposit PDA).
pub fn stake_deposit_is_public(pool: &Pubkey, program: &Pubkey, state: &StakePool) -> bool {
    let (default_authority, _) =
        Pubkey::find_program_address(&[pool.as_ref(), b"deposit"], program);
    state.stake_deposit_authority == default_authority
}

fn apply_fee(fee: Fee, amount: u64) -> u64 {
    if fee.denominator == 0 {
        return 0;
    }
    (u128::from(amount) * u128::from(fee.numerator)).div_ceil(u128::from(fee.denominator)) as u64
}

/// What a `DepositStake` costs, detached from the account so the API can quote
/// any size from the lane's last read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DepositTerms {
    pub total_lamports: u64,
    pub pool_token_supply: u64,
    pub stake_deposit_fee: Fee,
    pub sol_deposit_fee: Fee,
    pub stake_referral_fee: u8,
    /// Anyone may deposit (the pool uses its default deposit authority).
    pub public: bool,
}

impl DepositTerms {
    pub fn new(pool: &Pubkey, program: &Pubkey, state: &StakePool) -> Self {
        Self {
            total_lamports: state.total_lamports,
            pool_token_supply: state.pool_token_supply,
            stake_deposit_fee: state.stake_deposit_fee,
            sol_deposit_fee: state.sol_deposit_fee,
            stake_referral_fee: state.stake_referral_fee,
            public: stake_deposit_is_public(pool, program, state),
        }
    }

    /// LST received for a stake account holding `account_lamports` (its
    /// delegated stake plus the rent-exempt minimum), with the referral share
    /// paid back to the depositor's own account.
    pub fn out(&self, account_lamports: u64) -> Option<u64> {
        let stake_lamports = account_lamports.checked_sub(STAKE_ACCOUNT_RENT)?;
        let tokens = |lamports: u64| {
            if self.total_lamports == 0 || self.pool_token_supply == 0 {
                return lamports;
            }
            (u128::from(lamports) * u128::from(self.pool_token_supply)
                / u128::from(self.total_lamports)) as u64
        };
        let total_tokens = tokens(account_lamports);
        let stake_tokens = tokens(stake_lamports);
        let sol_tokens = total_tokens.checked_sub(stake_tokens)?;
        let fee = apply_fee(self.stake_deposit_fee, stake_tokens)
            + apply_fee(self.sol_deposit_fee, sol_tokens);
        let referral = fee * u64::from(self.stake_referral_fee) / 100;
        let user = total_tokens.checked_sub(fee)?;
        (user > 0).then_some(user + referral)
    }

    pub fn sol_per_lst(&self) -> Option<f64> {
        (self.pool_token_supply > 0)
            .then(|| self.total_lamports as f64 / self.pool_token_supply as f64)
    }
}

/// One SPL LST's pool, for `/v1/lsts` and stake routes (`lst_pool:{name}` dataset).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PoolProfile {
    pub lst: String,
    pub mint: String,
    pub program: String,
    pub pool: String,
    pub tvl_sol: f64,
    /// A stake deposit is currently accepted only when the pool caught up to this epoch.
    pub last_update_epoch: u64,
    pub current_epoch: u64,
    pub deposit: DepositTerms,
    pub delegation: serde_json::Value,
    /// Vote accounts whose stake the pool accepts via `DepositStake` (status Active).
    pub accepts_stake_from: Vec<String>,
    pub updated_at_unix_ms: u64,
}

/// LST received for a stake account holding `account_lamports`; see [`DepositTerms::out`].
#[cfg(test)]
pub fn deposit_stake_out(state: &StakePool, account_lamports: u64) -> Option<u64> {
    DepositTerms::new(&Pubkey::default(), &Pubkey::default(), state).out(account_lamports)
}

/// A stake account → LST route for one pool, valued in SOL at the pool rate.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StakeRoute {
    pub lst: String,
    pub pool: String,
    pub lst_received: f64,
    /// SOL value of the LST received at the pool rate.
    pub sol_value: f64,
    /// Shortfall vs the stake account's SOL, in bps (fees only; no market price involved).
    pub cost_bps: f64,
}

/// Every public pool that accepts stake delegated to `vote`, best value first.
pub fn stake_routes(profiles: &[PoolProfile], vote: &str, account_sol: f64) -> Vec<StakeRoute> {
    let lamports_f64 = account_sol * 1e9;
    if !account_sol.is_finite()
        || account_sol <= 0.0
        || !lamports_f64.is_finite()
        || !(1.0..=u64::MAX as f64).contains(&lamports_f64)
    {
        return Vec::new();
    }
    let lamports = lamports_f64 as u64;
    let mut routes: Vec<StakeRoute> = profiles
        .iter()
        .filter(|p| {
            p.last_update_epoch >= p.current_epoch
                && p.deposit.public
                && p.accepts_stake_from.iter().any(|v| v == vote)
        })
        .filter_map(|p| {
            let received = p.deposit.out(lamports)?;
            let sol_value = received as f64 * p.deposit.sol_per_lst()? / 1e9;
            Some(StakeRoute {
                lst: p.lst.clone(),
                pool: p.pool.clone(),
                lst_received: received as f64 / 1e9,
                sol_value,
                cost_bps: (1.0 - sol_value / account_sol) * 10_000.0,
            })
        })
        .collect();
    routes.sort_by(|a, b| b.sol_value.total_cmp(&a.sol_value));
    routes
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(vote: u8, active: u64, status: u8) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(ENTRY_LEN);
        bytes.extend(active.to_le_bytes());
        bytes.extend(0_u64.to_le_bytes()); // transient
        bytes.extend(7_u64.to_le_bytes()); // last update epoch
        bytes.extend(0_u64.to_le_bytes()); // transient seed suffix
        bytes.extend(0_u32.to_le_bytes()); // unused
        bytes.extend(0_u32.to_le_bytes()); // validator seed suffix
        bytes.push(status);
        bytes.extend([vote; 32]);
        bytes
    }

    fn list(entries: &[Vec<u8>]) -> Vec<u8> {
        let mut data = vec![2_u8];
        data.extend(100_u32.to_le_bytes());
        data.extend((entries.len() as u32).to_le_bytes());
        for e in entries {
            data.extend(e);
        }
        // Trailing capacity for unused validator slots.
        data.extend([0_u8; ENTRY_LEN * 3]);
        data
    }

    #[test]
    fn validator_list_decodes_entries_and_ignores_spare_capacity() {
        let data = list(&[entry(1, 600, 0), entry(2, 300, 0), entry(3, 100, 3)]);
        let validators = decode_validator_list(&data).unwrap();
        assert_eq!(validators.len(), 3);
        assert_eq!(validators[0].vote, Pubkey::new_from_array([1; 32]));
        assert_eq!(validators[2].status, ValidatorStatus::DeactivatingValidator);
        assert!(
            decode_validator_list(&[1, 0, 0, 0, 0, 0, 0, 0, 0]).is_err(),
            "not a ValidatorList"
        );
    }

    #[test]
    fn delegation_measures_concentration() {
        let validators = decode_validator_list(&list(&[
            entry(1, 600, 0),
            entry(2, 300, 0),
            entry(3, 100, 3),
        ]))
        .unwrap();
        let d = delegation(&validators, 2);
        assert_eq!((d.validators, d.active_validators), (3, 2));
        assert!((d.top1_share - 0.6).abs() < 1e-12);
        assert!((d.hhi - (0.36 + 0.09 + 0.01)).abs() < 1e-12);
        assert_eq!(d.validators_for_one_third, 1, "the largest alone holds 60%");
        assert_eq!(d.top.len(), 2);
        let even = delegation(
            &decode_validator_list(&list(&[
                entry(1, 1, 0),
                entry(2, 1, 0),
                entry(3, 1, 0),
                entry(4, 1, 0),
            ]))
            .unwrap(),
            4,
        );
        assert_eq!(even.validators_for_one_third, 2, "25% + 25% passes a third");
        assert!((even.hhi - 0.25).abs() < 1e-12);
    }

    #[test]
    fn sanctum_list_keeps_spl_pools_only() {
        let text = r#"
[[sanctum_lst_list]]
mint = "J1toso1uCk3RLmjorhTtrVwY9HJ7X8V9yYac6Y7kGCPn"
symbol = "JitoSOL"
[sanctum_lst_list.pool]
program = "Spl"
pool = "Jito4APyf642JPZPx3hGc6WWJ8zPKtRbRs4P815Awbb"
validator_list = "3R3nGZpQs2aZo5FDQvd2MUQ6R7KhAPainds6uT6uE2mn"

[[sanctum_lst_list]]
mint = "mSoLzYCxHdYgdzU16g5QSh3i5K3z3KZK7ytfqcJm7So"
symbol = "mSOL"
[sanctum_lst_list.pool]
program = "Marinade"
"#;
        let listed = parse_sanctum_list(text).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(
            (listed[0].symbol.as_str(), listed[0].program),
            ("JitoSOL", SPL_STAKE_POOL)
        );
    }

    fn pool_state(stake_fee: Fee, sol_fee: Fee, referral: u8) -> StakePool {
        StakePool {
            withdraw_bump: 0,
            stake_deposit_authority: Pubkey::new_unique(),
            validator_list: Pubkey::new_unique(),
            reserve_stake: Pubkey::new_unique(),
            pool_mint: Pubkey::new_unique(),
            manager_fee_account: Pubkey::new_unique(),
            token_program_id: Pubkey::new_unique(),
            total_lamports: 1_250_000_000_000,
            pool_token_supply: 1_000_000_000_000,
            last_update_epoch: 1,
            epoch_fee: Fee {
                denominator: 100,
                numerator: 4,
            },
            stake_deposit_fee: stake_fee,
            stake_withdrawal_fee: Fee {
                denominator: 0,
                numerator: 0,
            },
            stake_referral_fee: referral,
            sol_deposit_authority: None,
            sol_deposit_fee: sol_fee,
            sol_referral_fee: 0,
            sol_withdraw_authority: None,
            sol_withdrawal_fee: Fee {
                denominator: 0,
                numerator: 0,
            },
            last_epoch_pool_token_supply: 0,
            last_epoch_total_lamports: 0,
        }
    }

    #[test]
    fn deposit_stake_charges_stake_and_rent_portions_separately() {
        let none = Fee {
            denominator: 0,
            numerator: 0,
        };
        // 10 SOL of stake + rent, no fees: everything mints at 1.25 SOL per LST.
        let free = pool_state(none, none, 0);
        let account = 10_000_000_000 + STAKE_ACCOUNT_RENT;
        assert_eq!(deposit_stake_out(&free, account), Some(account * 4 / 5));
        // 0.1% on stake, 1% on the rent part, half of the fee referred back to us.
        let fees = pool_state(
            Fee {
                denominator: 1000,
                numerator: 1,
            },
            Fee {
                denominator: 100,
                numerator: 1,
            },
            50,
        );
        let stake_tokens = 8_000_000_000_u64;
        let rent_tokens = account * 4 / 5 - stake_tokens;
        let fee = stake_tokens.div_ceil(1000) + rent_tokens.div_ceil(100);
        assert_eq!(
            deposit_stake_out(&fees, account),
            Some(account * 4 / 5 - fee + fee / 2)
        );
        assert_eq!(
            deposit_stake_out(&free, STAKE_ACCOUNT_RENT - 1),
            None,
            "below rent is not a stake account"
        );
    }

    #[test]
    fn stake_routes_list_only_public_pools_that_hold_the_validator() {
        let none = Fee {
            denominator: 0,
            numerator: 0,
        };
        let profile = |lst: &str, public: bool, votes: &[&str], fee: Fee| PoolProfile {
            lst: lst.to_owned(),
            mint: String::new(),
            program: String::new(),
            pool: format!("pool-{lst}"),
            tvl_sol: 0.0,
            last_update_epoch: 5,
            current_epoch: 5,
            deposit: DepositTerms {
                total_lamports: 1_250_000_000_000,
                pool_token_supply: 1_000_000_000_000,
                stake_deposit_fee: fee,
                sol_deposit_fee: none,
                stake_referral_fee: 0,
                public,
            },
            delegation: serde_json::Value::Null,
            accepts_stake_from: votes.iter().map(|v| v.to_string()).collect(),
            updated_at_unix_ms: 0,
        };
        let profiles = [
            profile("cheap", true, &["v1", "v2"], none),
            profile(
                "dear",
                true,
                &["v1"],
                Fee {
                    denominator: 100,
                    numerator: 1,
                },
            ),
            profile("closed", false, &["v1"], none),
            profile("elsewhere", true, &["v9"], none),
            profile("stale", true, &["v1"], none),
        ];
        let profiles = profiles.map(|mut profile| {
            if profile.lst == "stale" {
                profile.last_update_epoch = 4;
            }
            profile
        });
        let routes = stake_routes(&profiles, "v1", 10.0);
        assert_eq!(
            routes.iter().map(|r| r.lst.as_str()).collect::<Vec<_>>(),
            ["cheap", "dear"],
            "best value first; closed and unrelated pools excluded"
        );
        assert!(
            routes[0].cost_bps.abs() < 0.01,
            "no fee: worth what was deposited, less rounding"
        );
        assert!(
            (routes[1].cost_bps - 100.0).abs() < 1.0,
            "1% stake deposit fee ≈ 100 bps"
        );
        assert!(
            stake_routes(&profiles, "v2", 0.001).is_empty(),
            "below rent is not a stake account"
        );
    }

    #[test]
    fn public_deposit_needs_the_default_deposit_authority() {
        let (program, pool) = (SPL_STAKE_POOL, Pubkey::new_unique());
        let mut state = pool_state(
            Fee {
                denominator: 0,
                numerator: 0,
            },
            Fee {
                denominator: 0,
                numerator: 0,
            },
            0,
        );
        state.stake_deposit_authority =
            Pubkey::find_program_address(&[pool.as_ref(), b"deposit"], &program).0;
        assert!(stake_deposit_is_public(&pool, &program, &state));
        state.stake_deposit_authority = Pubkey::new_unique();
        assert!(
            !stake_deposit_is_public(&pool, &program, &state),
            "a custom authority must co-sign"
        );
    }
}
