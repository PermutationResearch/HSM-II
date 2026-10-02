//! LST premium and discount routes as single Solana transactions.
//!
//! - **Premium** (the DEX pays more SOL per LST than the stake pool charges):
//!   `DepositSol` mints LST at the pool rate from the trader's native SOL, then
//!   the DEX sells exactly the minted LST for wSOL. The profit guard requires the
//!   wSOL account to grow by the SOL deposited plus the minimum profit.
//! - **Discount** (the DEX sells LST below the pool rate): the DEX buys LST with
//!   wSOL, `WithdrawSol` redeems it instantly from the pool's reserve straight
//!   into the wSOL account, and `SyncNative` makes the token balance reflect the
//!   lamports. The guard requires the wSOL account to end above its start plus
//!   the minimum profit.
//!
//! Instruction formats and fee math follow solana-program/stake-pool
//! (`instruction.rs` DepositSol = 14, WithdrawSol = 16; `state.rs` calc_* and
//! `Fee::apply`, which rounds the fee up). Sanctum's SP12…/SPMB… deployments run
//! the same bytecode with the same layout. `WithdrawSol` places no owner check on
//! its lamport destination, so a wSOL token account is accepted (simulated on all
//! three programs).

use crate::{
    atomic::PoolQuoter,
    lst_carry::{Fee, StakePool},
    sol_exec::Trader,
};
use anyhow::{bail, ensure, Context, Result};
use solana_sdk::{
    instruction::{AccountMeta, Instruction},
    pubkey,
    pubkey::Pubkey,
};

pub const STAKE_PROGRAM: Pubkey = pubkey!("Stake11111111111111111111111111111111111111");
pub const SYSVAR_CLOCK: Pubkey = pubkey!("SysvarC1ock11111111111111111111111111111111");
pub const SYSVAR_STAKE_HISTORY: Pubkey = pubkey!("SysvarStakeHistory1111111111111111111111111");
pub const SYSTEM_PROGRAM: Pubkey = pubkey!("11111111111111111111111111111111");
const DEPOSIT_SOL: u8 = 14;
const WITHDRAW_SOL: u8 = 16;
/// SPL Token `SyncNative`.
const SYNC_NATIVE: u8 = 17;

/// Everything a route needs about one SPL stake pool.
#[derive(Debug, Clone)]
pub struct PoolRoute {
    pub program: Pubkey,
    pub pool: Pubkey,
    pub withdraw_authority: Pubkey,
    pub state: StakePool,
    /// Reserve lamports a `WithdrawSol` can take (balance minus its rent-exempt minimum).
    pub reserve_available: u64,
}

impl PoolRoute {
    /// `program` is the pool account's owner; `reserve_lamports` and
    /// `reserve_rent` are the reserve stake account's balance and rent minimum.
    pub fn new(
        pool: Pubkey,
        program: Pubkey,
        state: StakePool,
        reserve_lamports: u64,
        reserve_rent: u64,
    ) -> Result<Self> {
        let (withdraw_authority, bump) =
            Pubkey::find_program_address(&[pool.as_ref(), b"withdraw"], &program);
        ensure!(
            bump == state.withdraw_bump,
            "stake pool {pool} stores withdraw bump {} but {program} derives {bump}: wrong program or layout",
            state.withdraw_bump
        );
        Ok(Self {
            program,
            pool,
            withdraw_authority,
            reserve_available: reserve_lamports.saturating_sub(reserve_rent),
            state,
        })
    }

    /// LST the depositor's account receives for `lamports`, with the referral
    /// share of the fee paid back to the same account. `None` if the pool is
    /// permissioned for SOL deposits or the deposit is too small.
    pub fn deposit_out(&self, lamports: u64) -> Option<u64> {
        if self.state.sol_deposit_authority.is_some() {
            return None;
        }
        let minted = if self.state.total_lamports == 0 || self.state.pool_token_supply == 0 {
            lamports
        } else {
            u64::try_from(
                u128::from(lamports) * u128::from(self.state.pool_token_supply)
                    / u128::from(self.state.total_lamports),
            )
            .ok()?
        };
        let fee = apply_fee(self.state.sol_deposit_fee, minted)?;
        let referral = fee * u64::from(self.state.sol_referral_fee) / 100;
        let user = minted.checked_sub(fee)?;
        (user > 0).then_some(user + referral)
    }

    /// Lamports `WithdrawSol` pays for `pool_tokens`. `None` if the pool is
    /// permissioned for SOL withdrawals, the amount rounds to zero, or the
    /// reserve cannot cover it.
    pub fn withdraw_out(&self, pool_tokens: u64) -> Option<u64> {
        if self.state.sol_withdraw_authority.is_some() || self.state.pool_token_supply == 0 {
            return None;
        }
        let fee = apply_fee(self.state.sol_withdrawal_fee, pool_tokens)?;
        let burnt = pool_tokens.checked_sub(fee)?;
        let lamports = u64::try_from(
            u128::from(burnt) * u128::from(self.state.total_lamports)
                / u128::from(self.state.pool_token_supply),
        )
        .ok()?;
        (lamports > 0 && lamports <= self.reserve_available).then_some(lamports)
    }

    /// `DepositSol`: `lamports` from `payer` (a plain system account) mint LST
    /// into `lst_account`, which also receives the referral share.
    pub fn deposit_sol(
        &self,
        payer: &Pubkey,
        lst_account: &Pubkey,
        lamports: u64,
    ) -> Result<Instruction> {
        ensure!(
            self.state.sol_deposit_authority.is_none(),
            "SOL deposits into this pool need its deposit authority's signature"
        );
        let mut data = vec![DEPOSIT_SOL];
        data.extend(lamports.to_le_bytes());
        Ok(Instruction {
            program_id: self.program,
            accounts: vec![
                AccountMeta::new(self.pool, false),
                AccountMeta::new_readonly(self.withdraw_authority, false),
                AccountMeta::new(self.state.reserve_stake, false),
                AccountMeta::new(*payer, true),
                AccountMeta::new(*lst_account, false),
                AccountMeta::new(self.state.manager_fee_account, false),
                // Referrer: our own account, so the referral share comes back.
                AccountMeta::new(*lst_account, false),
                AccountMeta::new(self.state.pool_mint, false),
                AccountMeta::new_readonly(SYSTEM_PROGRAM, false),
                AccountMeta::new_readonly(self.state.token_program_id, false),
            ],
            data,
        })
    }

    /// `WithdrawSol`: burns `pool_tokens` from `lst_account` (owned by `owner`)
    /// and pays the reserve's lamports to `lamports_to`.
    pub fn withdraw_sol(
        &self,
        owner: &Pubkey,
        lst_account: &Pubkey,
        lamports_to: &Pubkey,
        pool_tokens: u64,
    ) -> Result<Instruction> {
        ensure!(
            self.state.sol_withdraw_authority.is_none(),
            "SOL withdrawals from this pool need its withdraw authority's signature"
        );
        let mut data = vec![WITHDRAW_SOL];
        data.extend(pool_tokens.to_le_bytes());
        Ok(Instruction {
            program_id: self.program,
            accounts: vec![
                AccountMeta::new(self.pool, false),
                AccountMeta::new_readonly(self.withdraw_authority, false),
                AccountMeta::new_readonly(*owner, true),
                AccountMeta::new(*lst_account, false),
                AccountMeta::new(self.state.reserve_stake, false),
                AccountMeta::new(*lamports_to, false),
                AccountMeta::new(self.state.manager_fee_account, false),
                AccountMeta::new(self.state.pool_mint, false),
                AccountMeta::new_readonly(SYSVAR_CLOCK, false),
                AccountMeta::new_readonly(SYSVAR_STAKE_HISTORY, false),
                AccountMeta::new_readonly(STAKE_PROGRAM, false),
                AccountMeta::new_readonly(self.state.token_program_id, false),
            ],
            data,
        })
    }
}

/// `Fee::apply`: the fee rounds up; a zero denominator charges nothing.
fn apply_fee(fee: Fee, amount: u64) -> Option<u64> {
    if fee.denominator == 0 {
        return Some(0);
    }
    let numerator = u128::from(amount) * u128::from(fee.numerator);
    let denominator = u128::from(fee.denominator);
    u64::try_from(numerator.div_ceil(denominator)).ok()
}

/// SPL Token `SyncNative`: sets a wSOL account's amount to its lamports above rent.
pub fn sync_native(account: &Pubkey, token_program: &Pubkey) -> Instruction {
    Instruction {
        program_id: *token_program,
        accounts: vec![AccountMeta::new(*account, false)],
        data: vec![SYNC_NATIVE],
    }
}

/// The legs of one LST route and what it is expected to return.
#[derive(Debug, Clone)]
pub struct LstRoute {
    pub direction: Direction,
    pub legs: Vec<Instruction>,
    /// SOL (lamports) the route puts in.
    pub sol_in: u64,
    /// LST bought or minted along the way.
    pub lst_amount: u64,
    /// wSOL lamports the route is quoted to return.
    pub expected_sol_out: u64,
    /// Quote spent from outside the wSOL account (the premium route's native deposit).
    pub guard_extra: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    Premium,
    Discount,
}

/// Premium: deposit `sol_in` native SOL, sell the minted LST on `dex` for at
/// least `sol_in + min_profit` wSOL. `trader.base` is the LST, `trader.quote` wSOL.
/// `sell_minimum` is the DEX's own minimum out: `sol_in + min_profit` when
/// trading, 1 when measuring what the sale actually pays.
pub fn premium_route(
    pool: &PoolRoute,
    dex: &dyn PoolQuoter,
    trader: &Trader,
    sol_in: u64,
    sell_minimum: u64,
) -> Result<LstRoute> {
    let minted = pool
        .deposit_out(sol_in)
        .context("pool cannot take this SOL deposit")?;
    let expected = dex
        .quote_exact_in(true, minted)
        .context("DEX cannot fill the sale")?;
    Ok(LstRoute {
        direction: Direction::Premium,
        legs: vec![
            pool.deposit_sol(&trader.owner, &trader.base_account(), sol_in)?,
            dex.swap_instruction(trader, true, minted, sell_minimum)?,
        ],
        sol_in,
        lst_amount: minted,
        expected_sol_out: expected,
        guard_extra: sol_in,
    })
}

/// Discount: buy LST on `dex` with `sol_in` wSOL, redeem it with `WithdrawSol`
/// into the wSOL account, then `SyncNative`.
pub fn discount_route(
    pool: &PoolRoute,
    dex: &dyn PoolQuoter,
    trader: &Trader,
    sol_in: u64,
) -> Result<LstRoute> {
    let bought = dex
        .quote_exact_in(false, sol_in)
        .context("DEX cannot fill the purchase")?;
    let Some(expected) = pool.withdraw_out(bought) else {
        bail!(
            "pool cannot redeem {bought} LST instantly (reserve holds {} lamports above rent)",
            pool.reserve_available
        );
    };
    let wsol = trader.quote_account();
    Ok(LstRoute {
        direction: Direction::Discount,
        legs: vec![
            // The buy must deliver at least what WithdrawSol will burn.
            dex.swap_instruction(trader, false, sol_in, bought)?,
            pool.withdraw_sol(&trader.owner, &trader.base_account(), &wsol, bought)?,
            sync_native(&wsol, &trader.quote.program),
        ],
        sol_in,
        lst_amount: bought,
        expected_sol_out: expected,
        guard_extra: 0,
    })
}

// ------------------------------------------------------------ live ----

/// Builds the dry-run candidate for one atomic LST edge the lane found, or
/// `None` when the exact route no longer clears `min_profit + tip`. Re-reads
/// the stake pool and DEX state, so the route matches what would be sent now.
#[allow(clippy::too_many_arguments)]
pub async fn candidate(
    config: &crate::lst_carry::LstCarryConfig,
    rpc: &crate::meteora::RpcClient,
    http: &reqwest::Client,
    name: &str,
    direction: Direction,
    dex_pool: &str,
    sol_in: u64,
    min_profit: u64,
    tip: u64,
    simulate_as: &str,
) -> Result<Option<crate::sol_dry_run::ExecCandidate>> {
    use crate::sol_dry_run;
    let context = crate::lst_carry::route_context(config, name, rpc, http).await?;
    let dex = context
        .quoters
        .iter()
        .find(|quoter| quoter.pool_address() == dex_pool)
        .with_context(|| format!("{dex_pool} is no longer a loaded {name} pool"))?;
    let trader = sol_dry_run::trader(rpc, simulate_as, context.lst_mint, context.wsol_mint).await?;
    let route = match direction {
        Direction::Premium => premium_route(
            &context.pool,
            dex.as_ref(),
            &trader,
            sol_in,
            sol_in + min_profit,
        )?,
        Direction::Discount => discount_route(&context.pool, dex.as_ref(), &trader, sol_in)?,
    };
    let floor = route.sol_in.saturating_add(min_profit).saturating_add(tip);
    if route.expected_sol_out < floor {
        return Ok(None);
    }
    let tables = sol_dry_run::lookup_tables(
        rpc,
        http,
        &config.jupiter_url,
        &config.venues,
        context.lst_mint,
        context.wsol_mint,
        [sol_in, sol_in],
        &trader.owner,
    )
    .await
    .unwrap_or_default();
    let (buy_venue, sell_venue) = match route.direction {
        Direction::Premium => ("stake_pool".to_owned(), dex.venue().to_owned()),
        Direction::Discount => (dex.venue().to_owned(), "stake_pool".to_owned()),
    };
    Ok(Some(sol_dry_run::ExecCandidate {
        pair: format!("{name}/SOL"),
        route_key: format!("lst_{:?}:{name}:{dex_pool}:{sol_in}", route.direction).to_lowercase(),
        buy_venue,
        sell_venue,
        trader,
        legs: route.legs,
        quote_in: route.sol_in,
        guard_extra: route.guard_extra,
        base_amount: route.lst_amount,
        expected_quote_out: route.expected_sol_out,
        min_profit,
        tip_lamports: tip,
        observed_slot: dex.observed_slot(),
        lookup_tables: std::sync::Arc::new(tables),
    }))
}

// ------------------------------------------------------------ verify ----

/// `simulateTransaction` (no signature checks) that also returns the token
/// amount of each `read` account after the transaction, `None` if it is not a
/// token account.
async fn simulate_reading(
    http: &reqwest::Client,
    rpc_url: &str,
    transaction_b64: &str,
    read: &[Pubkey],
) -> Result<(serde_json::Value, Vec<Option<u64>>)> {
    use base64::{engine::general_purpose::STANDARD, Engine};
    let body = serde_json::json!({
        "jsonrpc": "2.0", "id": 1, "method": "simulateTransaction",
        "params": [transaction_b64, {
            "encoding": "base64", "sigVerify": false, "replaceRecentBlockhash": true,
            "commitment": "processed",
            "accounts": {"encoding": "base64", "addresses": read.iter().map(ToString::to_string).collect::<Vec<_>>()},
        }],
    });
    // Public RPCs rate-limit simulations hard: space them and back off on 429.
    let mut backoff = std::time::Duration::from_secs(2);
    let mut response = serde_json::Value::Null;
    for _ in 0..6 {
        tokio::time::sleep(std::time::Duration::from_millis(1_200)).await;
        response = http.post(rpc_url).json(&body).send().await?.json().await?;
        if response
            .pointer("/error/code")
            .and_then(serde_json::Value::as_i64)
            != Some(429)
        {
            break;
        }
        tokio::time::sleep(backoff).await;
        backoff *= 2;
    }
    if let Some(error) = response.get("error") {
        bail!("simulateTransaction failed: {error}");
    }
    let value = response["result"]["value"].clone();
    let amounts = (0..read.len())
        .map(|index| {
            let data = value["accounts"][index]["data"][0].as_str()?;
            let bytes = STANDARD.decode(data).ok()?;
            Some(u64::from_le_bytes(bytes.get(64..72)?.try_into().ok()?))
        })
        .collect();
    Ok((value, amounts))
}

/// Simulates the premium and discount routes of `name` at `sol` SOL on every
/// DEX pool, as `simulate_as` (any wallet holding enough SOL; nothing is
/// signed). Each route runs twice: without the guard, to measure what it pays
/// against our quote, and with the guard at `min_profit` = 1 lamport.
pub async fn verify(
    config: &crate::lst_carry::LstCarryConfig,
    name: &str,
    sol: f64,
    simulate_as: &str,
) -> Result<serde_json::Value> {
    use crate::{meteora::RpcClient, sol_dry_run, sol_exec};
    use solana_sdk::hash::Hash;
    let rpc = RpcClient::new(config.rpc_url.clone())?;
    let http = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .build()?;
    let context = crate::lst_carry::route_context(config, name, &rpc, &http).await?;
    let sol_in = (sol * 1e9) as u64;
    let trader =
        sol_dry_run::trader(&rpc, simulate_as, context.lst_mint, context.wsol_mint).await?;
    let tables = sol_dry_run::lookup_tables(
        &rpc,
        &http,
        &config.jupiter_url,
        &config.venues,
        context.lst_mint,
        context.wsol_mint,
        [sol_in, sol_in],
        &trader.owner,
    )
    .await
    .unwrap_or_default();
    let (lst_account, wsol_account) = (trader.base_account(), trader.quote_account());
    let envelope = sol_exec::RouteEnvelope {
        payer: trader.owner,
        compute_unit_limit: 600_000,
        priority_micro_lamports: 0,
        // Verification only: the wallet's token accounts are created in the transaction.
        token_accounts: vec![
            (trader.base.mint, trader.base.program),
            (trader.quote.mint, trader.quote.program),
        ],
        tip: None,
    };
    let wrap = || {
        vec![
            // A plain SOL transfer into the wSOL account (the same instruction as a tip).
            sol_exec::tip(&trader.owner, &wsol_account, sol_in),
            sync_native(&wsol_account, &trader.quote.program),
        ]
    };
    let run = |legs: Vec<Instruction>, guard_minimum: u64| {
        let instructions = sol_exec::compose(
            &envelope,
            legs,
            sol_exec::assert_token_amount_at_least(&wsol_account, guard_minimum),
        );
        sol_exec::compile(&trader.owner, &instructions, &tables, Hash::default())
            .and_then(|tx| sol_exec::to_base64(&tx))
    };
    let mut results = Vec::new();
    for dex in &context.quoters {
        for direction in [Direction::Premium, Direction::Discount] {
            let setup = if direction == Direction::Discount {
                wrap()
            } else {
                Vec::new()
            };
            let measured = match direction {
                Direction::Premium => {
                    premium_route(&context.pool, dex.as_ref(), &trader, sol_in, 1)
                }
                Direction::Discount => discount_route(&context.pool, dex.as_ref(), &trader, sol_in),
            };
            let route = match measured {
                Ok(route) => route,
                Err(error) => {
                    results.push(serde_json::json!({"pool": dex.pool_address(), "venue": dex.venue(), "direction": direction, "error": format!("{error:#}")}));
                    continue;
                }
            };
            let (pre_sim, pre) = simulate_reading(
                &http,
                rpc.url(),
                &run(setup.clone(), 0)?,
                &[wsol_account, lst_account],
            )
            .await?;
            let legs: Vec<Instruction> = setup
                .iter()
                .cloned()
                .chain(route.legs.iter().cloned())
                .collect();
            let (post_sim, post) = simulate_reading(
                &http,
                rpc.url(),
                &run(legs.clone(), 0)?,
                &[wsol_account, lst_account],
            )
            .await?;
            let (pre_wsol, post_wsol) = (pre[0].unwrap_or(0), post[0].unwrap_or(0));
            // Signed: a losing discount route ends below its starting wSOL balance.
            let spent_from_wsol = if direction == Direction::Discount {
                i128::from(sol_in)
            } else {
                0
            };
            let simulated_out = post_sim["err"]
                .is_null()
                .then(|| i128::from(post_wsol) - i128::from(pre_wsol) + spent_from_wsol);
            // Same route with the trading minimums and the guard at 1 lamport of profit.
            let guarded_route = match direction {
                Direction::Premium => {
                    premium_route(&context.pool, dex.as_ref(), &trader, sol_in, sol_in + 1)?
                }
                Direction::Discount => route.clone(),
            };
            let guarded_legs: Vec<Instruction> =
                setup.iter().cloned().chain(guarded_route.legs).collect();
            let guard_minimum = pre_wsol + route.guard_extra + 1;
            let (guarded, _) =
                simulate_reading(&http, rpc.url(), &run(guarded_legs, guard_minimum)?, &[]).await?;
            results.push(serde_json::json!({
                "pool": dex.pool_address(),
                "venue": dex.venue(),
                "direction": direction,
                "sol_in": sol_in,
                "lst_amount": route.lst_amount,
                "quoted_sol_out": route.expected_sol_out,
                "simulated_sol_out": simulated_out,
                "quote_minus_simulated": simulated_out.map(|out| i128::from(route.expected_sol_out) - out),
                "lst_left_over": post[1].zip(pre[1]).map(|(after, before)| after as i128 - before as i128),
                "edge_bps": simulated_out.map(|out| (out as f64 / sol_in as f64 - 1.0) * 10_000.0),
                "unguarded_error": post_sim["err"],
                "setup_error": pre_sim["err"],
                "guarded_ok": guarded["err"].is_null(),
                "guarded_error": guarded["err"],
                "units": post_sim["unitsConsumed"],
            }));
        }
    }
    Ok(serde_json::json!({
        "lst": name,
        "pool": context.pool.pool.to_string(),
        "program": context.pool.program.to_string(),
        "sol_per_lst": context.pool.state.total_lamports as f64 / context.pool.state.pool_token_supply.max(1) as f64,
        "reserve_available_sol": context.pool.reserve_available as f64 / 1e9,
        "simulate_as": trader.owner.to_string(),
        "lookup_tables": tables.len(),
        "routes": results,
        "note": "Keyless simulations. Token accounts are created inside the verification transactions; live routes require them to exist. guarded_ok is true only when the route clears 1 lamport of profit.",
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPL_TOKEN: Pubkey = pubkey!("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA");

    fn state(deposit_fee: Fee, withdrawal_fee: Fee, referral: u8) -> StakePool {
        StakePool {
            stake_deposit_authority: Pubkey::new_unique(),
            withdraw_bump: 0,
            validator_list: Pubkey::new_unique(),
            reserve_stake: Pubkey::new_unique(),
            pool_mint: Pubkey::new_unique(),
            manager_fee_account: Pubkey::new_unique(),
            token_program_id: SPL_TOKEN,
            // 1.25 SOL per LST.
            total_lamports: 1_250_000_000_000,
            pool_token_supply: 1_000_000_000_000,
            last_update_epoch: 1,
            epoch_fee: Fee {
                denominator: 100,
                numerator: 4,
            },
            stake_deposit_fee: Fee {
                denominator: 0,
                numerator: 0,
            },
            stake_referral_fee: 0,
            stake_withdrawal_fee: Fee {
                denominator: 1000,
                numerator: 1,
            },
            sol_deposit_authority: None,
            sol_deposit_fee: deposit_fee,
            sol_referral_fee: referral,
            sol_withdraw_authority: None,
            sol_withdrawal_fee: withdrawal_fee,
            last_epoch_pool_token_supply: 0,
            last_epoch_total_lamports: 0,
        }
    }

    fn route(state: StakePool, reserve: u64) -> PoolRoute {
        let program = Pubkey::new_unique();
        let pool = Pubkey::new_unique();
        let (_, bump) = Pubkey::find_program_address(&[pool.as_ref(), b"withdraw"], &program);
        PoolRoute::new(
            pool,
            program,
            StakePool {
                withdraw_bump: bump,
                ..state
            },
            reserve,
            2_282_880,
        )
        .unwrap()
    }

    #[test]
    fn deposit_mints_at_the_rate_rounding_the_fee_up_and_returns_the_referral_share() {
        // 0.1% fee, half of it to the referrer (us).
        let pool = route(
            state(
                Fee {
                    denominator: 1000,
                    numerator: 1,
                },
                Fee {
                    denominator: 0,
                    numerator: 0,
                },
                50,
            ),
            0,
        );
        // 1 SOL -> 0.8 LST minted; fee ceil(800_000_000 / 1000) = 800_000; referral 400_000 back.
        assert_eq!(
            pool.deposit_out(1_000_000_000),
            Some(800_000_000 - 800_000 + 400_000)
        );
        // A fee of 0.0003 tokens on 3 raw units still costs a whole unit (ceil).
        let tiny = route(
            state(
                Fee {
                    denominator: 10_000,
                    numerator: 1,
                },
                Fee {
                    denominator: 0,
                    numerator: 0,
                },
                0,
            ),
            0,
        );
        assert_eq!(tiny.deposit_out(4), Some(2), "3 minted, fee rounds up to 1");
        let mut gated = state(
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
        gated.sol_deposit_authority = Some(Pubkey::new_unique());
        assert_eq!(
            route(gated, 0).deposit_out(1_000_000_000),
            None,
            "permissioned deposits are not a route"
        );
    }

    #[test]
    fn withdrawal_pays_the_rate_after_fee_and_never_exceeds_the_reserve() {
        let reserve = 2_282_880 + 1_000_000_000;
        let pool = route(
            state(
                Fee {
                    denominator: 0,
                    numerator: 0,
                },
                Fee {
                    denominator: 1000,
                    numerator: 1,
                },
                0,
            ),
            reserve,
        );
        assert_eq!(
            pool.reserve_available, 1_000_000_000,
            "rent stays in the reserve"
        );
        // 0.4 LST: fee ceil(400_000) = 400_000 burnt to manager; 399_600_000 * 1.25 = 499_500_000.
        assert_eq!(pool.withdraw_out(400_000_000), Some(499_500_000));
        assert_eq!(pool.withdraw_out(800_000_000), Some(999_000_000));
        assert_eq!(pool.withdraw_out(900_000_000), None, "beyond the reserve");
    }

    #[test]
    fn instructions_match_the_stake_pool_layout() {
        let pool = route(
            state(
                Fee {
                    denominator: 0,
                    numerator: 0,
                },
                Fee {
                    denominator: 0,
                    numerator: 0,
                },
                0,
            ),
            u64::MAX,
        );
        let (payer, lst, wsol) = (
            Pubkey::new_unique(),
            Pubkey::new_unique(),
            Pubkey::new_unique(),
        );
        let deposit = pool.deposit_sol(&payer, &lst, 5).unwrap();
        assert_eq!(deposit.data, [14, 5, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(deposit.accounts.len(), 10);
        assert!(
            deposit.accounts[3].is_signer && deposit.accounts[3].pubkey == payer,
            "lamports come from the signer"
        );
        assert_eq!(
            (deposit.accounts[4].pubkey, deposit.accounts[6].pubkey),
            (lst, lst),
            "referrer is our own account"
        );
        assert_eq!(deposit.accounts[1].pubkey, pool.withdraw_authority);

        let withdraw = pool.withdraw_sol(&payer, &lst, &wsol, 7).unwrap();
        assert_eq!(withdraw.data, [16, 7, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(withdraw.accounts.len(), 12);
        assert!(withdraw.accounts[2].is_signer);
        assert_eq!(
            withdraw.accounts[5].pubkey, wsol,
            "lamports land in the wSOL account"
        );
        assert_eq!(withdraw.accounts[10].pubkey, STAKE_PROGRAM);

        let sync = sync_native(&wsol, &SPL_TOKEN);
        assert_eq!(
            (sync.data.as_slice(), sync.accounts.len()),
            (&[17_u8][..], 1)
        );
    }

    #[test]
    fn a_stored_bump_from_another_program_is_refused() {
        let mut other = state(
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
        let (program, pool) = (Pubkey::new_unique(), Pubkey::new_unique());
        let (_, bump) = Pubkey::find_program_address(&[pool.as_ref(), b"withdraw"], &program);
        other.withdraw_bump = bump.wrapping_sub(1);
        let error = PoolRoute::new(pool, program, other, 0, 0).unwrap_err();
        assert!(
            error.to_string().contains("wrong program or layout"),
            "{error}"
        );
    }
}
