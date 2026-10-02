//! Raydium CLMM (`CAMMCzo5YL8w4VFF8KVHrK22GGUsp5VTaW7grrKgrWqK`) exact-input quotes.
//!
//! The swap math, tick/bitmap navigation, dynamic fee and limit-order matching are
//! vendored from raydium-io/raydium-clmm @ ed1eb415 (program redeployed
//! ~2026-09-28) with only Anchor glue replaced (see `error.rs`, `states/mod.rs`,
//! `swap.rs`). A quote replays `swap_internal` on scratch copies of one snapshot:
//! the pool, its AmmConfig, the bitmap extension, the initialized tick arrays the
//! swap can reach in either direction, both mints and the Clock sysvar, all read
//! in one `getMultipleAccounts` so they share a slot. The Clock's
//! `unix_timestamp` stands in for the block timestamp (dynamic-fee reference
//! decay and the `open_time` gate).

mod error;
mod libraries;
mod states;
mod swap;

use crate::{
    atomic::PoolQuoter,
    meteora::RpcClient,
    sol_exec::{Trader, TOKEN_2022_PROGRAM, TOKEN_PROGRAM},
};
use anyhow::{bail, ensure, Context, Result};
use solana_sdk::{
    instruction::{AccountMeta, Instruction},
    pubkey,
    pubkey::Pubkey,
    sysvar,
};
use states::{decode, AmmConfig, PoolState, TickArrayBitmapExtension, TickArrayState};
use std::collections::{BTreeSet, HashMap};

pub const PROGRAM_ID: Pubkey = pubkey!("CAMMCzo5YL8w4VFF8KVHrK22GGUsp5VTaW7grrKgrWqK");
const TICK_ARRAY_SEED: &[u8] = b"tick_array";
/// Initialized tick arrays fetched in each direction from the current one.
const TICK_ARRAYS_PER_DIRECTION: usize = 10;
/// Anchor discriminator: sha256("global:swap_v2")[..8].
const SWAP_V2: [u8; 8] = [43, 4, 237, 11, 26, 201, 30, 98];

pub fn tick_array_address(pool: &Pubkey, start_tick_index: i32) -> Pubkey {
    Pubkey::find_program_address(
        &[
            TICK_ARRAY_SEED,
            pool.as_ref(),
            &start_tick_index.to_be_bytes(),
        ],
        &PROGRAM_ID,
    )
    .0
}

pub fn bitmap_extension_address(pool: &Pubkey) -> Pubkey {
    TickArrayBitmapExtension::key(*pool)
}

/// Start indexes of the initialized tick arrays a swap from the current price
/// would visit, `per_direction` deep in each direction, in the order
/// `swap_internal` walks them (first array, then `next_initialized_tick_array_start_index`).
fn reachable_tick_arrays(
    pool: &PoolState,
    extension: &Option<TickArrayBitmapExtension>,
    per_direction: usize,
) -> [Vec<i32>; 2] {
    [true, false].map(|zero_for_one| {
        let mut starts = Vec::new();
        let Ok((_, mut start)) = pool.get_first_initialized_tick_array(extension, zero_for_one)
        else {
            return starts;
        };
        starts.push(start);
        while starts.len() < per_direction {
            match pool.next_initialized_tick_array_start_index(extension, start, zero_for_one) {
                Ok(Some(next)) => {
                    start = next;
                    starts.push(next);
                }
                _ => break,
            }
        }
        starts
    })
}

/// Snapshot of one pool (not `Debug`: it holds ~10 KB per tick array).
#[derive(Clone)]
pub struct RaydiumClmmPoolState {
    pub address: Pubkey,
    pub pool: PoolState,
    pub amm_config: AmmConfig,
    pub bitmap_extension: Option<TickArrayBitmapExtension>,
    /// Initialized tick arrays by start index; a swap that needs any other array
    /// is refused rather than guessed.
    pub tick_arrays: HashMap<i32, TickArrayState>,
    /// Clock sysvar `unix_timestamp` from the same snapshot.
    pub block_timestamp: u64,
    /// Pair base is token_0 (else token_1).
    pub pair_base_is_token_0: bool,
    /// Token-2022 mints with extensions (possible transfer fees) are not priced.
    pub quotable: bool,
    pub slot: u64,
}

impl RaydiumClmmPoolState {
    /// Net output of an exact-input swap (`zero_for_one` = token_0 in), or the
    /// program error that would abort it.
    pub fn simulate_exact_input(
        &self,
        zero_for_one: bool,
        amount_in: u64,
    ) -> std::result::Result<u64, error::ErrorCode> {
        let mut pool = self.pool;
        let mut tick_arrays = self.tick_arrays.clone();
        let mut extension = self.bitmap_extension;
        swap::exact_input(
            &self.address,
            &self.amm_config,
            &mut pool,
            &mut tick_arrays,
            &mut extension,
            amount_in,
            zero_for_one,
            self.block_timestamp,
        )
    }

    /// Start indexes of the tick arrays an exact-input swap walks, in walk order:
    /// the shortest prefix of the loaded arrays that fills it, plus one spare so a
    /// small price move before landing does not run out of arrays.
    fn tick_arrays_for_swap(&self, zero_for_one: bool, amount_in: u64) -> Result<Vec<i32>> {
        let [down, up] = reachable_tick_arrays(
            &self.pool,
            &self.bitmap_extension,
            TICK_ARRAYS_PER_DIRECTION,
        );
        let walk: Vec<i32> = if zero_for_one { down } else { up }
            .into_iter()
            .filter(|start| self.tick_arrays.contains_key(start))
            .collect();
        for used in 1..=walk.len() {
            let mut pool = self.pool;
            let mut arrays: HashMap<i32, TickArrayState> = walk[..used]
                .iter()
                .map(|start| (*start, self.tick_arrays[start]))
                .collect();
            let mut extension = self.bitmap_extension;
            let result = std::panic::catch_unwind(move || {
                swap::exact_input(
                    &self.address,
                    &self.amm_config,
                    &mut pool,
                    &mut arrays,
                    &mut extension,
                    amount_in,
                    zero_for_one,
                    self.block_timestamp,
                )
            });
            match result {
                Ok(Ok(_)) => return Ok(walk[..(used + 1).min(walk.len())].to_vec()),
                Ok(Err(error::ErrorCode::NotEnoughTickArrayAccount)) => continue,
                Ok(Err(error)) => bail!("swap fails: {error:?}"),
                Err(_) => bail!("swap math overflowed"),
            }
        }
        bail!("swap needs more than the {} loaded tick arrays", walk.len())
    }
}

impl PoolQuoter for RaydiumClmmPoolState {
    fn venue(&self) -> &'static str {
        "raydium_clmm"
    }

    fn pool_address(&self) -> String {
        self.address.to_string()
    }

    fn quote_exact_in(&self, base_to_quote: bool, amount_in: u64) -> Option<u64> {
        if !self.quotable || amount_in == 0 {
            return None;
        }
        let zero_for_one = base_to_quote == self.pair_base_is_token_0;
        // The vendored math panics (like the program) on arithmetic overflow; a panic
        // is a failed swap, not a crash of the scanner.
        std::panic::catch_unwind(|| self.simulate_exact_input(zero_for_one, amount_in))
            .ok()?
            .ok()
    }

    fn observed_slot(&self) -> u64 {
        self.slot
    }

    fn swap_instruction(
        &self,
        trader: &Trader,
        base_to_quote: bool,
        amount_in: u64,
        min_out: u64,
    ) -> Result<Instruction> {
        let zero_for_one = base_to_quote == self.pair_base_is_token_0;
        let (_, user_in, _, user_out) = trader.legs(base_to_quote);
        let pool = &self.pool;
        let (vault_in, vault_out, mint_in, mint_out) = if zero_for_one {
            (
                pool.token_vault_0,
                pool.token_vault_1,
                pool.token_mint_0,
                pool.token_mint_1,
            )
        } else {
            (
                pool.token_vault_1,
                pool.token_vault_0,
                pool.token_mint_1,
                pool.token_mint_0,
            )
        };
        let mut accounts = vec![
            AccountMeta::new_readonly(trader.owner, true),
            AccountMeta::new_readonly(pool.amm_config, false),
            AccountMeta::new(self.address, false),
            AccountMeta::new(user_in, false),
            AccountMeta::new(user_out, false),
            AccountMeta::new(vault_in, false),
            AccountMeta::new(vault_out, false),
            AccountMeta::new(pool.observation_key, false),
            AccountMeta::new_readonly(TOKEN_PROGRAM, false),
            AccountMeta::new_readonly(TOKEN_2022_PROGRAM, false),
            AccountMeta::new_readonly(crate::sol_exec::MEMO_PROGRAM, false),
            AccountMeta::new_readonly(mint_in, false),
            AccountMeta::new_readonly(mint_out, false),
        ];
        // Remaining accounts: the bitmap extension (when the pool has one), then the
        // tick arrays in the order the program walks them.
        if self.bitmap_extension.is_some() {
            accounts.push(AccountMeta::new(
                bitmap_extension_address(&self.address),
                false,
            ));
        }
        for start in self.tick_arrays_for_swap(zero_for_one, amount_in)? {
            accounts.push(AccountMeta::new(
                tick_array_address(&self.address, start),
                false,
            ));
        }
        let mut data = SWAP_V2.to_vec();
        data.extend_from_slice(&amount_in.to_le_bytes());
        data.extend_from_slice(&min_out.to_le_bytes());
        data.extend_from_slice(&0_u128.to_le_bytes()); // no sqrt price limit
        data.push(1); // is_base_input: amount is the exact input
        Ok(Instruction {
            program_id: PROGRAM_ID,
            accounts,
            data,
        })
    }
}

impl RpcClient {
    pub async fn load_raydium_clmm_pool(
        &self,
        address: Pubkey,
        pair_base_mint: &Pubkey,
    ) -> Result<RaydiumClmmPoolState> {
        let extension_key = bitmap_extension_address(&address);
        // The arrays to read depend on the current tick, so read pool + extension
        // first, then everything in one batch; retry once if the price moved so far
        // that the batch lacks the first array of either direction.
        for _ in 0..2 {
            let first = self
                .get_multiple_accounts(&[address, extension_key], None)
                .await?;
            let account = first.accounts[0]
                .as_ref()
                .context("Raydium CLMM pool not found")?;
            ensure!(
                account.owner == PROGRAM_ID,
                "account is not owned by the Raydium CLMM program"
            );
            let pool = decode::decode_pool_state(&account.data)?;
            let extension = decode_extension(first.accounts[1].as_ref(), &address)?;
            let starts: BTreeSet<i32> =
                reachable_tick_arrays(&pool, &extension, TICK_ARRAYS_PER_DIRECTION)
                    .into_iter()
                    .flatten()
                    .collect();

            let mut keys = vec![
                address,
                pool.amm_config,
                extension_key,
                pool.token_mint_0,
                pool.token_mint_1,
                sysvar::clock::ID,
            ];
            keys.extend(
                starts
                    .iter()
                    .map(|start| tick_array_address(&address, *start)),
            );
            let batch = self.get_multiple_accounts(&keys, None).await?;
            let get = |index: usize| {
                batch.accounts[index]
                    .as_ref()
                    .with_context(|| format!("account {} missing", keys[index]))
            };

            let pool_account = get(0)?;
            ensure!(pool_account.owner == PROGRAM_ID, "pool owner changed");
            let pool = decode::decode_pool_state(&pool_account.data)?;
            let config_account = get(1)?;
            ensure!(
                config_account.owner == PROGRAM_ID,
                "AmmConfig is not owned by the Raydium CLMM program"
            );
            let amm_config = decode::decode_amm_config(&config_account.data)?;
            let bitmap_extension = decode_extension(batch.accounts[2].as_ref(), &address)?;
            let quotable = [get(3)?, get(4)?]
                .iter()
                .all(|mint| !(mint.owner == TOKEN_2022_PROGRAM && mint.data.len() > 82));
            // Clock: slot u64, epoch_start_timestamp i64, epoch u64, leader_schedule_epoch u64, unix_timestamp i64.
            let unix_timestamp = i64::from_le_bytes(
                get(5)?
                    .data
                    .get(32..40)
                    .context("Clock layout")?
                    .try_into()?,
            );

            let mut tick_arrays = HashMap::new();
            for (offset, start) in starts.iter().enumerate() {
                let Some(account) = &batch.accounts[6 + offset] else {
                    continue;
                };
                ensure!(
                    account.owner == PROGRAM_ID,
                    "tick array {start} is not owned by the Raydium CLMM program"
                );
                let array = decode::decode_tick_array(&account.data)?;
                ensure!(
                    array.pool_id == address && array.start_tick_index == *start,
                    "tick array PDA for {start} holds pool {} start {}",
                    array.pool_id,
                    array.start_tick_index
                );
                tick_arrays.insert(*start, array);
            }

            // Re-derive from the batch's own pool state: the first array in each
            // direction must be present or every quote in that direction would fail.
            let first_arrays_loaded = reachable_tick_arrays(&pool, &bitmap_extension, 1)
                .iter()
                .flatten()
                .all(|start| tick_arrays.contains_key(start));
            if !first_arrays_loaded {
                continue;
            }

            let pair_base_is_token_0 = pool.token_mint_0 == *pair_base_mint;
            ensure!(
                pair_base_is_token_0 || pool.token_mint_1 == *pair_base_mint,
                "Raydium CLMM pool {address} does not trade {pair_base_mint}"
            );
            return Ok(RaydiumClmmPoolState {
                address,
                pool,
                amm_config,
                bitmap_extension,
                tick_arrays,
                block_timestamp: u64::try_from(unix_timestamp)?,
                pair_base_is_token_0,
                quotable,
                slot: batch.slot,
            });
        }
        bail!("Raydium CLMM pool {address} price kept moving across tick arrays during the read")
    }
}

fn decode_extension(
    account: Option<&solana_sdk::account::Account>,
    pool: &Pubkey,
) -> Result<Option<TickArrayBitmapExtension>> {
    let Some(account) = account else {
        return Ok(None);
    };
    ensure!(
        account.owner == PROGRAM_ID,
        "bitmap extension is not owned by the Raydium CLMM program"
    );
    let extension = decode::decode_bitmap_extension(&account.data)?;
    ensure!(
        extension.pool_id == *pool,
        "bitmap extension belongs to pool {}",
        extension.pool_id
    );
    Ok(Some(extension))
}

#[cfg(test)]
mod tests;
