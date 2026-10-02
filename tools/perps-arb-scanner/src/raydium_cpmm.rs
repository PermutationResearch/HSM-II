//! Raydium CPMM (raydium-cp-swap) exact-input quotes.
//!
//! Ported from raydium-io/raydium-cp-swap @ 59fb845a (2026-09-10):
//! `curve/calculator.rs::swap_base_input`, `curve/fees.rs`,
//! `curve/constant_product.rs`, `states/pool.rs` (reserves exclude accrued
//! protocol/fund/creator fees; status bit 2 disables swaps; `open_time` gate).

use crate::{atomic::PoolQuoter, meteora::RpcClient, sol_exec::Trader};
use anyhow::{ensure, Context, Result};
use solana_sdk::{
    instruction::{AccountMeta, Instruction},
    pubkey::Pubkey,
};
use std::{
    str::FromStr,
    time::{SystemTime, UNIX_EPOCH},
};

pub const PROGRAM: &str = "CPMMoo8L3F4NbTegBCKVNunggL7H1ZpdTHKxQB5qKP1C";
pub const TOKEN_2022_PROGRAM: &str = "TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb";
const FEE_DENOMINATOR: u128 = 1_000_000;
const POOL_STATE_LEN: usize = 637;
const SWAP_STATUS_BIT: u8 = 2;
/// Anchor discriminator: sha256("global:swap_base_input")[..8].
const SWAP_BASE_INPUT: [u8; 8] = [143, 190, 90, 218, 196, 30, 51, 222];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rates {
    pub trade: u64,
    pub creator: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PoolAccount {
    pub amm_config: Pubkey,
    pub token_0_vault: Pubkey,
    pub token_1_vault: Pubkey,
    pub token_0_mint: Pubkey,
    pub token_1_mint: Pubkey,
    pub token_0_program: Pubkey,
    pub token_1_program: Pubkey,
    pub observation_key: Pubkey,
    pub status: u8,
    pub accrued_fees_0: u128,
    pub accrued_fees_1: u128,
    pub open_time: u64,
    /// 0 = creator fee on input for both directions, 1 = only token0 input, 2 = only token1 input.
    pub creator_fee_on: u8,
    pub enable_creator_fee: bool,
}

fn u64_at(data: &[u8], offset: usize) -> Option<u64> {
    data.get(offset..offset + 8)?
        .try_into()
        .ok()
        .map(u64::from_le_bytes)
}

fn key_at(data: &[u8], offset: usize) -> Option<Pubkey> {
    data.get(offset..offset + 32)?
        .try_into()
        .ok()
        .map(Pubkey::new_from_array)
}

pub fn decode_pool(data: &[u8]) -> Result<PoolAccount> {
    ensure!(
        data.len() >= POOL_STATE_LEN,
        "CPMM pool account is {} bytes, expected {POOL_STATE_LEN}",
        data.len()
    );
    let key = |offset| key_at(data, offset).context("CPMM pool layout");
    let fee = |offset| {
        u64_at(data, offset)
            .map(u128::from)
            .context("CPMM pool fees")
    };
    Ok(PoolAccount {
        amm_config: key(8)?,
        token_0_vault: key(72)?,
        token_1_vault: key(104)?,
        token_0_mint: key(168)?,
        token_1_mint: key(200)?,
        token_0_program: key(232)?,
        token_1_program: key(264)?,
        observation_key: key(296)?,
        status: data[329],
        accrued_fees_0: fee(341)? + fee(357)? + fee(397)?,
        accrued_fees_1: fee(349)? + fee(365)? + fee(405)?,
        open_time: u64_at(data, 373).context("open_time")?,
        creator_fee_on: data[389],
        enable_creator_fee: data[390] != 0,
    })
}

/// AmmConfig: trade_fee_rate @12, creator_fee_rate @108 (denominator 1e6).
pub fn decode_amm_config(data: &[u8]) -> Result<Rates> {
    Ok(Rates {
        trade: u64_at(data, 12).context("AmmConfig trade_fee_rate")?,
        creator: u64_at(data, 108).context("AmmConfig creator_fee_rate")?,
    })
}

fn ceil_fee(amount: u128, rate: u64) -> u128 {
    (amount * u128::from(rate)).div_ceil(FEE_DENOMINATOR)
}

/// `CurveCalculator::swap_base_input`: net output for `amount_in` (after transfer
/// fees, which this adapter refuses to model by rejecting Token-2022 mints).
pub fn swap_base_input(
    amount_in: u64,
    reserve_in: u128,
    reserve_out: u128,
    rates: Rates,
    creator_fee_on_input: bool,
) -> Option<u64> {
    let amount_in = u128::from(amount_in);
    let net_in = if creator_fee_on_input {
        amount_in.checked_sub(ceil_fee(amount_in, rates.trade + rates.creator))?
    } else {
        amount_in.checked_sub(ceil_fee(amount_in, rates.trade))?
    };
    let swapped = net_in.checked_mul(reserve_out)? / reserve_in.checked_add(net_in)?;
    let out = if creator_fee_on_input {
        swapped
    } else {
        swapped.checked_sub(ceil_fee(swapped, rates.creator))?
    };
    u64::try_from(out).ok().filter(|out| *out > 0)
}

#[derive(Debug, Clone)]
pub struct CpmmPoolState {
    pub address: Pubkey,
    pub pool: PoolAccount,
    pub reserve_0: u128,
    pub reserve_1: u128,
    pub rates: Rates,
    /// Pair base is token0 (else token1).
    pub pair_base_is_token_0: bool,
    /// Token-2022 mints with extensions (possible transfer fees) are not priced.
    pub quotable: bool,
    pub slot: u64,
}

impl CpmmPoolState {
    fn swap_enabled(&self) -> bool {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        self.pool.status & (1 << SWAP_STATUS_BIT) == 0 && now >= self.pool.open_time
    }
}

impl PoolQuoter for CpmmPoolState {
    fn venue(&self) -> &'static str {
        "raydium_cpmm"
    }

    fn pool_address(&self) -> String {
        self.address.to_string()
    }

    fn quote_exact_in(&self, base_to_quote: bool, amount_in: u64) -> Option<u64> {
        if !self.quotable || !self.swap_enabled() {
            return None;
        }
        let zero_for_one = base_to_quote == self.pair_base_is_token_0;
        let (reserve_in, reserve_out) = if zero_for_one {
            (self.reserve_0, self.reserve_1)
        } else {
            (self.reserve_1, self.reserve_0)
        };
        let creator_fee_on_input = match self.pool.creator_fee_on {
            0 => true,
            1 => zero_for_one,
            2 => !zero_for_one,
            _ => return None,
        };
        let rates = Rates {
            trade: self.rates.trade,
            creator: if self.pool.enable_creator_fee {
                self.rates.creator
            } else {
                0
            },
        };
        swap_base_input(
            amount_in,
            reserve_in,
            reserve_out,
            rates,
            creator_fee_on_input,
        )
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
        let program = Pubkey::from_str(PROGRAM)?;
        let (_, user_in, _, user_out) = trader.legs(base_to_quote);
        let zero_for_one = base_to_quote == self.pair_base_is_token_0;
        let pool = &self.pool;
        let (vault_in, vault_out, program_in, program_out, mint_in, mint_out) = if zero_for_one {
            (
                pool.token_0_vault,
                pool.token_1_vault,
                pool.token_0_program,
                pool.token_1_program,
                pool.token_0_mint,
                pool.token_1_mint,
            )
        } else {
            (
                pool.token_1_vault,
                pool.token_0_vault,
                pool.token_1_program,
                pool.token_0_program,
                pool.token_1_mint,
                pool.token_0_mint,
            )
        };
        let authority = Pubkey::find_program_address(&[b"vault_and_lp_mint_auth_seed"], &program).0;
        let mut data = SWAP_BASE_INPUT.to_vec();
        data.extend_from_slice(&amount_in.to_le_bytes());
        data.extend_from_slice(&min_out.to_le_bytes());
        Ok(Instruction {
            program_id: program,
            accounts: vec![
                AccountMeta::new_readonly(trader.owner, true),
                AccountMeta::new_readonly(authority, false),
                AccountMeta::new_readonly(pool.amm_config, false),
                AccountMeta::new(self.address, false),
                AccountMeta::new(user_in, false),
                AccountMeta::new(user_out, false),
                AccountMeta::new(vault_in, false),
                AccountMeta::new(vault_out, false),
                AccountMeta::new_readonly(program_in, false),
                AccountMeta::new_readonly(program_out, false),
                AccountMeta::new_readonly(mint_in, false),
                AccountMeta::new_readonly(mint_out, false),
                AccountMeta::new(pool.observation_key, false),
            ],
            data,
        })
    }
}

fn token_amount(data: &[u8]) -> Option<u128> {
    u64_at(data, 64).map(u128::from)
}

impl RpcClient {
    pub async fn load_cpmm_pool(
        &self,
        address: Pubkey,
        pair_base_mint: &Pubkey,
    ) -> Result<CpmmPoolState> {
        let first = self.get_multiple_accounts(&[address], None).await?;
        let account = first.accounts[0].as_ref().context("CPMM pool not found")?;
        ensure!(
            account.owner == Pubkey::from_str(PROGRAM)?,
            "account is not a Raydium CPMM pool"
        );
        let pool = decode_pool(&account.data)?;
        let keys = [
            address,
            pool.amm_config,
            pool.token_0_vault,
            pool.token_1_vault,
            pool.token_0_mint,
            pool.token_1_mint,
        ];
        let batch = self.get_multiple_accounts(&keys, None).await?;
        let get = |index: usize| {
            batch.accounts[index]
                .as_ref()
                .with_context(|| format!("account {} missing", keys[index]))
        };
        let pool = decode_pool(&get(0)?.data)?;
        let rates = decode_amm_config(&get(1)?.data)?;
        let reserve_0 = token_amount(&get(2)?.data)
            .and_then(|vault| vault.checked_sub(pool.accrued_fees_0))
            .context("token0 reserve")?;
        let reserve_1 = token_amount(&get(3)?.data)
            .and_then(|vault| vault.checked_sub(pool.accrued_fees_1))
            .context("token1 reserve")?;
        let token_2022 = Pubkey::from_str(TOKEN_2022_PROGRAM)?;
        let quotable = [get(4)?, get(5)?]
            .iter()
            .all(|mint| !(mint.owner == token_2022 && mint.data.len() > 82));
        let pair_base_is_token_0 = pool.token_0_mint == *pair_base_mint;
        ensure!(
            pair_base_is_token_0 || pool.token_1_mint == *pair_base_mint,
            "CPMM pool {address} does not trade {pair_base_mint}"
        );
        Ok(CpmmPoolState {
            address,
            pool,
            reserve_0,
            reserve_1,
            rates,
            pair_base_is_token_0,
            quotable,
            slot: batch.slot,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATES: Rates = Rates {
        trade: 2_500,
        creator: 1_000,
    };

    #[test]
    fn fee_on_input_charges_trade_plus_creator_before_the_curve() {
        // in 1,000,000: total fee ceil(1e6 * 3500 / 1e6) = 3,500 → net 996,500.
        // out = floor(996,500 * 2e9 / (1e9 + 996,500)) = 1,991,015.
        assert_eq!(
            swap_base_input(1_000_000, 1_000_000_000, 2_000_000_000, RATES, true),
            Some(1_991_015)
        );
    }

    #[test]
    fn fee_on_output_takes_the_creator_share_from_the_swapped_amount() {
        // net in 1e6 - 2,500 = 997,500; swapped = floor(997,500 * 2e9 / 1,000,997,500) = 1,993,011;
        // creator = ceil(1,993,011 * 1000 / 1e6) = 1,994 → out 1,991,017.
        assert_eq!(
            swap_base_input(1_000_000, 1_000_000_000, 2_000_000_000, RATES, false),
            Some(1_991_017)
        );
    }

    #[test]
    fn dust_that_rounds_to_zero_is_not_a_quote() {
        assert_eq!(swap_base_input(1, 1_000_000_000, 1_000, RATES, true), None);
    }
}
