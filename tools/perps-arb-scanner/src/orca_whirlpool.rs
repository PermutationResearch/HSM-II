//! Orca Whirlpool exact-input quotes through Orca's own Rust crates:
//! `orca_whirlpools_core` 2.1.1 for the swap math and `orca_whirlpools_client`
//! 6.0.0 (the last release on solana 2.x) for account decoding and PDAs.
//!
//! Mirrors the official SDK's `swap_instructions` (rust-sdk/whirlpool/src/swap.rs):
//! five tick arrays around the current tick (missing ones are uninitialized),
//! and the oracle only for adaptive-fee pools. The adaptive-fee timestamp is the
//! chain's Clock sysvar from the same snapshot, not the local wall clock.

use crate::{atomic::PoolQuoter, meteora::RpcClient, sol_exec::Trader};
use anyhow::{bail, ensure, Context, Result};
use orca_whirlpools_client::{
    get_oracle_address, get_tick_array_address, AccountsType, Oracle, RemainingAccountsInfo,
    RemainingAccountsSlice, SwapV2, SwapV2InstructionArgs, TickArray, Whirlpool, WHIRLPOOL_ID,
};
use orca_whirlpools_core::{
    get_tick_array_start_tick_index, swap_quote_by_input_token, OracleFacade, TickArrayFacade,
    TickFacade, WhirlpoolFacade, TICK_ARRAY_SIZE,
};
use solana_sdk::{
    instruction::{AccountMeta, Instruction},
    pubkey::Pubkey,
    sysvar,
};
use std::str::FromStr;

const TOKEN_2022_PROGRAM: &str = "TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb";
/// Tick arrays fetched per quote: the current one, two above, two below.
const TICK_ARRAYS: usize = 5;

fn uninitialized_tick_array(start_tick_index: i32) -> TickArrayFacade {
    TickArrayFacade {
        start_tick_index,
        ticks: [TickFacade::default(); TICK_ARRAY_SIZE],
    }
}

/// Start indexes in the SDK's order: current, +1, +2, -1, -2 arrays.
pub fn tick_array_start_indexes(tick_current_index: i32, tick_spacing: u16) -> [i32; TICK_ARRAYS] {
    let start = get_tick_array_start_tick_index(tick_current_index, tick_spacing);
    let offset = i32::from(tick_spacing) * TICK_ARRAY_SIZE as i32;
    [
        start,
        start + offset,
        start + 2 * offset,
        start - offset,
        start - 2 * offset,
    ]
}

/// A pool is adaptive-fee iff its fee-tier index seed differs from its tick spacing.
pub fn is_adaptive_fee(whirlpool: &Whirlpool) -> bool {
    whirlpool.tick_spacing != u16::from_le_bytes(whirlpool.fee_tier_index_seed)
}

#[derive(Debug, Clone)]
pub struct WhirlpoolState {
    pub address: Pubkey,
    pub whirlpool: WhirlpoolFacade,
    pub token_mint_a: Pubkey,
    pub token_mint_b: Pubkey,
    pub token_vault_a: Pubkey,
    pub token_vault_b: Pubkey,
    pub tick_array_starts: [i32; TICK_ARRAYS],
    pub tick_arrays: [TickArrayFacade; TICK_ARRAYS],
    pub oracle: Option<OracleFacade>,
    pub timestamp: u64,
    /// Pair base is token A (else token B).
    pub pair_base_is_a: bool,
    /// Token-2022 mints with extensions (possible transfer fees) are not priced.
    pub quotable: bool,
    pub slot: u64,
}

impl PoolQuoter for WhirlpoolState {
    fn venue(&self) -> &'static str {
        "orca_whirlpool"
    }

    fn pool_address(&self) -> String {
        self.address.to_string()
    }

    fn quote_exact_in(&self, base_to_quote: bool, amount_in: u64) -> Option<u64> {
        if !self.quotable || amount_in == 0 {
            return None;
        }
        // The specified (input) token is A when selling base and base is A, or
        // buying base with quote when quote is A.
        let input_is_a = base_to_quote == self.pair_base_is_a;
        let quote = swap_quote_by_input_token(
            amount_in,
            input_is_a,
            0,
            self.whirlpool,
            self.oracle,
            self.tick_arrays.into(),
            self.timestamp,
            None,
            None,
        )
        .ok()?;
        // The quote stops early when the five fetched arrays run out of liquidity.
        (quote.token_in == amount_in && quote.token_est_out > 0).then_some(quote.token_est_out)
    }

    fn observed_slot(&self) -> u64 {
        self.slot
    }

    /// Mirrors the official SDK: three tick arrays in the fixed slots, the other
    /// two as supplemental arrays, and the oracle PDA. The program's sparse-swap
    /// sequence sorts them by direction and treats missing arrays as empty.
    fn swap_instruction(
        &self,
        trader: &Trader,
        base_to_quote: bool,
        amount_in: u64,
        min_out: u64,
    ) -> Result<Instruction> {
        let a_to_b = base_to_quote == self.pair_base_is_a;
        let (base_is_a, base, quote) = (self.pair_base_is_a, trader.base, trader.quote);
        let (side_a, side_b) = if base_is_a {
            (base, quote)
        } else {
            (quote, base)
        };
        ensure!(
            side_a.mint == self.token_mint_a && side_b.mint == self.token_mint_b,
            "trader mints do not match Whirlpool {}",
            self.address
        );
        let (owner_a, owner_b) = if base_is_a {
            (trader.base_account(), trader.quote_account())
        } else {
            (trader.quote_account(), trader.base_account())
        };
        let arrays = self
            .tick_array_starts
            .map(|start| get_tick_array_address(&self.address, start).map(|(key, _)| key));
        let arrays: Vec<Pubkey> = arrays.into_iter().collect::<std::result::Result<_, _>>()?;
        let supplemental: Vec<AccountMeta> = arrays[3..]
            .iter()
            .map(|key| AccountMeta::new(*key, false))
            .collect();
        let instruction = SwapV2 {
            token_program_a: side_a.program,
            token_program_b: side_b.program,
            memo_program: crate::sol_exec::MEMO_PROGRAM,
            token_authority: trader.owner,
            whirlpool: self.address,
            token_mint_a: self.token_mint_a,
            token_mint_b: self.token_mint_b,
            token_owner_account_a: owner_a,
            token_vault_a: self.token_vault_a,
            token_owner_account_b: owner_b,
            token_vault_b: self.token_vault_b,
            tick_array0: arrays[0],
            tick_array1: arrays[1],
            tick_array2: arrays[2],
            oracle: get_oracle_address(&self.address)?.0,
        }
        .instruction_with_remaining_accounts(
            SwapV2InstructionArgs {
                amount: amount_in,
                other_amount_threshold: min_out,
                // 0 = no explicit limit; the program uses the min/max sqrt price.
                sqrt_price_limit: 0,
                amount_specified_is_input: true,
                a_to_b,
                remaining_accounts_info: Some(RemainingAccountsInfo {
                    slices: vec![RemainingAccountsSlice {
                        accounts_type: AccountsType::SupplementalTickArrays,
                        length: u8::try_from(supplemental.len())?,
                    }],
                }),
            },
            &supplemental,
        );
        Ok(instruction)
    }
}

impl RpcClient {
    pub async fn load_whirlpool(
        &self,
        address: Pubkey,
        pair_base_mint: &Pubkey,
    ) -> Result<WhirlpoolState> {
        // Tick arrays are chosen from the current tick, so read the pool first and
        // retry once if the price crossed into another array before the batch read.
        for _ in 0..2 {
            let first = self.get_multiple_accounts(&[address], None).await?;
            let account = first.accounts[0].as_ref().context("Whirlpool not found")?;
            ensure!(
                account.owner == WHIRLPOOL_ID,
                "account is not owned by the Whirlpool program"
            );
            let whirlpool = Whirlpool::from_bytes(&account.data).context("decoding Whirlpool")?;
            let starts =
                tick_array_start_indexes(whirlpool.tick_current_index, whirlpool.tick_spacing);
            let mut keys = vec![address];
            for start in starts {
                keys.push(
                    get_tick_array_address(&address, start)
                        .context("tick array PDA")?
                        .0,
                );
            }
            keys.push(get_oracle_address(&address).context("oracle PDA")?.0);
            keys.extend([
                whirlpool.token_mint_a,
                whirlpool.token_mint_b,
                sysvar::clock::ID,
            ]);
            let batch = self.get_multiple_accounts(&keys, None).await?;

            let whirlpool = Whirlpool::from_bytes(
                &batch.accounts[0]
                    .as_ref()
                    .context("Whirlpool vanished")?
                    .data,
            )?;
            if tick_array_start_indexes(whirlpool.tick_current_index, whirlpool.tick_spacing)
                != starts
            {
                continue;
            }
            let tick_arrays = decode_tick_arrays(starts, &batch.accounts[1..=TICK_ARRAYS])?;
            let oracle = if is_adaptive_fee(&whirlpool) {
                let account = batch.accounts[6]
                    .as_ref()
                    .context("adaptive-fee pool without an oracle")?;
                Some(
                    Oracle::from_bytes(&account.data)
                        .context("decoding oracle")?
                        .into(),
                )
            } else {
                None
            };
            let token_2022 = Pubkey::from_str(TOKEN_2022_PROGRAM)?;
            let quotable = batch.accounts[7..9].iter().all(|mint| {
                mint.as_ref()
                    .is_some_and(|mint| !(mint.owner == token_2022 && mint.data.len() > 82))
            });
            let clock = batch.accounts[9].as_ref().context("Clock sysvar")?;
            // Clock: slot u64, epoch_start_timestamp i64, epoch u64, leader_schedule_epoch u64, unix_timestamp i64.
            let unix_timestamp =
                i64::from_le_bytes(clock.data.get(32..40).context("Clock layout")?.try_into()?);
            let pair_base_is_a = whirlpool.token_mint_a == *pair_base_mint;
            ensure!(
                pair_base_is_a || whirlpool.token_mint_b == *pair_base_mint,
                "Whirlpool {address} does not trade {pair_base_mint}"
            );
            return Ok(WhirlpoolState {
                address,
                token_mint_a: whirlpool.token_mint_a,
                token_mint_b: whirlpool.token_mint_b,
                token_vault_a: whirlpool.token_vault_a,
                token_vault_b: whirlpool.token_vault_b,
                tick_array_starts: starts,
                whirlpool: whirlpool.into(),
                tick_arrays,
                oracle,
                timestamp: u64::try_from(unix_timestamp)?,
                pair_base_is_a,
                quotable,
                slot: batch.slot,
            });
        }
        bail!("Whirlpool {address} price kept moving across tick arrays during the read")
    }
}

/// Fetched arrays decoded; missing ones stay uninitialized, as in the official SDK.
fn decode_tick_arrays(
    starts: [i32; TICK_ARRAYS],
    accounts: &[Option<solana_sdk::account::Account>],
) -> Result<[TickArrayFacade; TICK_ARRAYS]> {
    let mut tick_arrays = starts.map(uninitialized_tick_array);
    for (slot, account) in tick_arrays.iter_mut().zip(accounts) {
        if let Some(account) = account {
            *slot = TickArray::from_bytes(&account.data)
                .context("decoding tick array")?
                .into();
        }
    }
    Ok(tick_arrays)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tick_array_starts_follow_the_sdk_order_and_floor_negative_ticks() {
        // spacing 64 → arrays span 88 * 64 = 5,632 ticks.
        assert_eq!(
            tick_array_start_indexes(100, 64),
            [0, 5_632, 11_264, -5_632, -11_264]
        );
        // A negative tick floors to the array below zero, not towards zero.
        assert_eq!(tick_array_start_indexes(-1, 64)[0], -5_632);
    }

    #[test]
    fn tick_array_pda_uses_the_decimal_string_seed() {
        let pool = Pubkey::new_unique();
        let expected =
            Pubkey::find_program_address(&[b"tick_array", pool.as_ref(), b"-5632"], &WHIRLPOOL_ID)
                .0;
        assert_eq!(get_tick_array_address(&pool, -5_632).unwrap().0, expected);
    }
}
