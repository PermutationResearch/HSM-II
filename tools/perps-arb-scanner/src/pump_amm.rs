//! Pump AMM (PumpSwap) exact-input quotes, including the fee program's tiers.
//!
//! Ported from @pump-fun/pump-swap-sdk 1.20.0 (`src/sdk/{buy,sell,fees,util}.ts`)
//! and the published IDLs (pump-fun/pump-public-docs). The sell-base-in and
//! buy-exact-quote-in formulas were matched byte-for-byte against live on-chain
//! Buy/Sell events on 2026-09-30.
//!
//! Reserves are not stored in the pool: base = base vault balance, quote =
//! quote vault balance + `virtual_quote_reserves` (i128).

use crate::{
    atomic::PoolQuoter,
    meteora::RpcClient,
    sol_exec::{ata, Trader},
};
use anyhow::{ensure, Context, Result};
use solana_sdk::{
    instruction::{AccountMeta, Instruction},
    pubkey::Pubkey,
};
use std::str::FromStr;

pub const AMM_PROGRAM: &str = "pAMMBay6oceH9fJKBRHGP5D4bD4sWpmSwMn52FMfXEA";
pub const FEE_PROGRAM: &str = "pfeeUxB6jkeY1Hxd7CsFCAjcbHA9rWtchMGdZ6VojVZ";
pub const PUMP_PROGRAM: &str = "6EF8rrecthR5Dkzon8Nwu78hRvfCKubJ14M5uBEwF6P";
const WSOL: &str = "So11111111111111111111111111111111111111112";
const TOKEN_2022_NATIVE_MINT: &str = "9pan9bMn5HatX4EJdBwg9VgCa7Uz5HL8N1m5D3NdXejP";
const USDC: &str = "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v";
const TOKEN_2022_PROGRAM: &str = "TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb";
const POOL_DISCRIMINATOR: [u8; 8] = [241, 154, 109, 4, 17, 177, 109, 188];
const GLOBAL_CONFIG_DISCRIMINATOR: [u8; 8] = [149, 8, 156, 202, 160, 252, 176, 217];
const FEE_CONFIG_DISCRIMINATOR: [u8; 8] = [143, 52, 146, 187, 219, 123, 76, 155];
/// Mayhem-mode pools price market cap off this fixed supply.
const MAYHEM_SUPPLY: u128 = 1_000_000_000_000_000;
/// FeeConfig account sizes that gate optional trailing fields (offlinePumpAmm.ts:80-82).
const FEE_CONFIG_WITH_STABLE_TIERS: usize = 4073;
const FEE_CONFIG_WITH_EXOTIC_FEES: usize = 4097;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Fees {
    pub lp_bps: u64,
    pub protocol_bps: u64,
    pub creator_bps: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeeTier {
    pub threshold: u128,
    pub fees: Fees,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FeeConfig {
    pub flat_fees: Fees,
    pub fee_tiers: Vec<FeeTier>,
    pub stable_fee_tiers: Vec<FeeTier>,
    pub exotic_flat_fees: Fees,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GlobalConfig {
    pub disable_flags: u8,
    pub creator_fee_configurable: bool,
    pub protocol_fee_recipients: [Pubkey; 8],
    /// Mayhem-mode pools pay protocol fees to these eight instead.
    pub reserved_fee_recipients: [Pubkey; 8],
    pub buyback_fee_recipients: [Pubkey; 8],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PoolAccount {
    pub creator: Pubkey,
    pub base_mint: Pubkey,
    pub quote_mint: Pubkey,
    pub pool_base_token_account: Pubkey,
    pub pool_quote_token_account: Pubkey,
    pub coin_creator: Pubkey,
    pub is_mayhem_mode: bool,
    pub is_cashback_coin: bool,
    pub virtual_quote_reserves: i128,
    pub creator_fee_bps: u64,
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn bytes<const N: usize>(&self, offset: usize) -> Option<[u8; N]> {
        self.0.get(offset..offset + N)?.try_into().ok()
    }
    fn u8(&self, offset: usize) -> Option<u8> {
        self.0.get(offset).copied()
    }
    fn u32(&self, offset: usize) -> Option<u32> {
        self.bytes(offset).map(u32::from_le_bytes)
    }
    fn u64(&self, offset: usize) -> Option<u64> {
        self.bytes(offset).map(u64::from_le_bytes)
    }
    fn u128(&self, offset: usize) -> Option<u128> {
        self.bytes(offset).map(u128::from_le_bytes)
    }
    fn i128(&self, offset: usize) -> Option<i128> {
        self.bytes(offset).map(i128::from_le_bytes)
    }
    fn pubkey(&self, offset: usize) -> Option<Pubkey> {
        self.bytes::<32>(offset).map(Pubkey::new_from_array)
    }
}

/// Pool layout from idl/pump_amm.json. Older, shorter pools read trailing fields as zero.
pub fn decode_pool(data: &[u8]) -> Result<PoolAccount> {
    ensure!(
        data.get(..8) == Some(&POOL_DISCRIMINATOR[..]),
        "not a Pump AMM pool account"
    );
    let r = Reader(data);
    let key = |offset| r.pubkey(offset).context("pool account too short");
    Ok(PoolAccount {
        creator: key(11)?,
        base_mint: key(43)?,
        quote_mint: key(75)?,
        pool_base_token_account: key(139)?,
        pool_quote_token_account: key(171)?,
        coin_creator: r.pubkey(211).unwrap_or_default(),
        is_mayhem_mode: r.u8(243).unwrap_or(0) != 0,
        is_cashback_coin: r.u8(244).unwrap_or(0) != 0,
        virtual_quote_reserves: r.i128(245).unwrap_or(0),
        creator_fee_bps: r.u64(261).unwrap_or(0),
    })
}

pub fn decode_global_config(data: &[u8]) -> Result<GlobalConfig> {
    ensure!(
        data.get(..8) == Some(&GLOBAL_CONFIG_DISCRIMINATOR[..]),
        "not a Pump AMM GlobalConfig account"
    );
    let r = Reader(data);
    let keys = |offset: usize| -> Result<[Pubkey; 8]> {
        let mut keys = [Pubkey::default(); 8];
        for (index, key) in keys.iter_mut().enumerate() {
            *key = r
                .pubkey(offset + 32 * index)
                .context("GlobalConfig too short")?;
        }
        Ok(keys)
    };
    // reserved_fee_recipient @385 is followed by reserved_fee_recipients[7] @417+1.
    let mut reserved_fee_recipients = [Pubkey::default(); 8];
    reserved_fee_recipients[0] = r.pubkey(385).context("GlobalConfig too short")?;
    for index in 0..7 {
        reserved_fee_recipients[index + 1] = r
            .pubkey(418 + 32 * index)
            .context("GlobalConfig too short")?;
    }
    Ok(GlobalConfig {
        // admin(32) lp(8) protocol(8) → disable_flags at 56
        disable_flags: r.u8(56).context("GlobalConfig too short")?,
        protocol_fee_recipients: keys(57)?,
        reserved_fee_recipients,
        // ... is_cashback_enabled @642, buyback_fee_recipients[8] @643
        buyback_fee_recipients: keys(643)?,
        // ... boost_enabled @939, creator_fee_configurable @940
        creator_fee_configurable: r.u8(940).unwrap_or(0) != 0,
    })
}

fn read_fees(r: &Reader, offset: usize) -> Option<Fees> {
    Some(Fees {
        lp_bps: r.u64(offset)?,
        protocol_bps: r.u64(offset + 8)?,
        creator_bps: r.u64(offset + 16)?,
    })
}

fn read_tiers(r: &Reader, offset: usize) -> Option<(Vec<FeeTier>, usize)> {
    let count = r.u32(offset)? as usize;
    let mut tiers = Vec::with_capacity(count);
    let mut cursor = offset + 4;
    for _ in 0..count {
        tiers.push(FeeTier {
            threshold: r.u128(cursor)?,
            fees: read_fees(r, cursor + 16)?,
        });
        cursor += 40;
    }
    Some((tiers, cursor))
}

/// FeeConfig: bump, admin, flat_fees, fee_tiers, [stable_fee_tiers], [exotic_flat_fees].
pub fn decode_fee_config(data: &[u8]) -> Result<FeeConfig> {
    ensure!(
        data.get(..8) == Some(&FEE_CONFIG_DISCRIMINATOR[..]),
        "not a Pump FeeConfig account"
    );
    let r = Reader(data);
    let flat_fees = read_fees(&r, 41).context("FeeConfig flat fees")?;
    let (fee_tiers, after_tiers) = read_tiers(&r, 65).context("FeeConfig fee tiers")?;
    let mut config = FeeConfig {
        flat_fees,
        fee_tiers,
        ..FeeConfig::default()
    };
    if data.len() >= FEE_CONFIG_WITH_STABLE_TIERS {
        let (stable, after_stable) =
            read_tiers(&r, after_tiers).context("FeeConfig stable tiers")?;
        config.stable_fee_tiers = stable;
        if data.len() >= FEE_CONFIG_WITH_EXOTIC_FEES {
            config.exotic_flat_fees =
                read_fees(&r, after_stable).context("FeeConfig exotic fees")?;
        }
    }
    Ok(config)
}

/// `calculateFeeTier`: below the first threshold use the first tier, otherwise
/// the highest tier whose threshold the market cap reaches.
pub fn fee_tier(tiers: &[FeeTier], market_cap: u128) -> Option<Fees> {
    let first = tiers.first()?;
    if market_cap < first.threshold {
        return Some(first.fees);
    }
    tiers
        .iter()
        .rev()
        .find(|tier| market_cap >= tier.threshold)
        .map(|tier| tier.fees)
}

/// Which schedule applies (`feesForQuoteMint`) and the per-pool creator overrides.
pub fn effective_fees(
    fee_config: &FeeConfig,
    global: &GlobalConfig,
    pool: &PoolAccount,
    canonical: bool,
    market_cap: u128,
) -> Option<Fees> {
    let quote = pool.quote_mint.to_string();
    let sol_like =
        pool.quote_mint == Pubkey::default() || quote == WSOL || quote == TOKEN_2022_NATIVE_MINT;
    let mut fees = if !canonical {
        fee_config.flat_fees
    } else if sol_like {
        fee_tier(&fee_config.fee_tiers, market_cap)?
    } else if quote == USDC {
        fee_tier(&fee_config.stable_fee_tiers, market_cap)?
    } else if fee_config.exotic_flat_fees != Fees::default() {
        fee_config.exotic_flat_fees
    } else {
        fee_config.flat_fees
    };
    if global.creator_fee_configurable && pool.creator_fee_bps > 0 {
        fees.creator_bps = pool.creator_fee_bps;
    }
    if pool.coin_creator == Pubkey::default() {
        fees.creator_bps = 0;
    }
    Some(fees)
}

fn ceil_div(a: u128, b: u128) -> u128 {
    a.div_ceil(b)
}

fn fee(amount: u128, bps: u64) -> u128 {
    ceil_div(amount * u128::from(bps), 10_000)
}

/// `sellBaseInput`: base in → net quote out to the user.
pub fn sell_base_in(
    base_in: u64,
    base_reserve: u128,
    quote_reserve: u128,
    quote_vault: u128,
    fees: Fees,
) -> Option<u64> {
    if base_in == 0 || base_reserve == 0 {
        return None;
    }
    let base_in = u128::from(base_in);
    let out = quote_reserve.checked_mul(base_in)? / base_reserve.checked_add(base_in)?;
    let lp = fee(out, fees.lp_bps);
    // The program pays out of the real vault; it must hold the gross minus LP share.
    if quote_vault < out.checked_sub(lp)? {
        return None;
    }
    let user = out
        .checked_sub(lp)?
        .checked_sub(fee(out, fees.protocol_bps))?
        .checked_sub(fee(out, fees.creator_bps))?;
    u64::try_from(user).ok()
}

/// `buyQuoteInput` (instruction `buy_exact_quote_in`): quote in → base out.
pub fn buy_quote_in(
    quote_in: u64,
    base_reserve: u128,
    quote_reserve: u128,
    fees: Fees,
) -> Option<u64> {
    let quote_in = u128::from(quote_in);
    let total_bps = u128::from(fees.lp_bps + fees.protocol_bps + fees.creator_bps);
    let mut effective = quote_in * 10_000 / (10_000 + total_bps);
    let charged = effective
        + fee(effective, fees.lp_bps)
        + fee(effective, fees.protocol_bps)
        + fee(effective, fees.creator_bps);
    if charged > quote_in {
        effective = effective.checked_sub(charged - quote_in)?;
    }
    // The SDK (and program) deliberately price `effective - 1`.
    let priced = effective.checked_sub(1)?;
    if priced == 0 {
        return None;
    }
    let out = base_reserve.checked_mul(priced)? / quote_reserve.checked_add(priced)?;
    u64::try_from(out).ok().filter(|out| *out > 0)
}

/// Canonical pools are created by the pump bonding-curve program's pool authority.
pub fn pump_pool_authority(base_mint: &Pubkey) -> Result<Pubkey> {
    let program = Pubkey::from_str(PUMP_PROGRAM)?;
    Ok(Pubkey::find_program_address(&[b"pool-authority", base_mint.as_ref()], &program).0)
}

/// Canonical pool address: index 0, creator = pump pool authority, quote = WSOL.
pub fn canonical_pool(base_mint: &Pubkey) -> Result<Pubkey> {
    let program = Pubkey::from_str(AMM_PROGRAM)?;
    let creator = pump_pool_authority(base_mint)?;
    let quote = Pubkey::from_str(WSOL)?;
    let index = 0_u16.to_le_bytes();
    Ok(Pubkey::find_program_address(
        &[
            b"pool",
            &index,
            creator.as_ref(),
            base_mint.as_ref(),
            quote.as_ref(),
        ],
        &program,
    )
    .0)
}

pub fn global_config_address() -> Result<Pubkey> {
    Ok(Pubkey::find_program_address(&[b"global_config"], &Pubkey::from_str(AMM_PROGRAM)?).0)
}

pub fn fee_config_address() -> Result<Pubkey> {
    let amm = Pubkey::from_str(AMM_PROGRAM)?;
    Ok(Pubkey::find_program_address(
        &[b"fee_config", amm.as_ref()],
        &Pubkey::from_str(FEE_PROGRAM)?,
    )
    .0)
}

/// A priced snapshot of one pool, oriented to the caller's (base, quote) pair.
#[derive(Debug, Clone)]
pub struct PumpPoolState {
    pub address: Pubkey,
    pub base_reserve: u128,
    pub quote_vault: u128,
    pub effective_quote: u128,
    pub fees: Option<Fees>,
    pub buy_disabled: bool,
    pub sell_disabled: bool,
    /// False when the pair's base is the pool's quote (reversed orientation).
    pub pair_base_is_pool_base: bool,
    pub pool: PoolAccount,
    pub global: GlobalConfig,
    pub slot: u64,
}

const BUY_EXACT_QUOTE_IN: [u8; 8] = [198, 46, 21, 82, 180, 217, 232, 112];
const SELL: [u8; 8] = [51, 230, 133, 164, 1, 127, 131, 173];

impl PumpPoolState {
    /// `buy_exact_quote_in` (quote in) or `sell` (base in) with the accounts of
    /// pump-swap-sdk 1.20.0 `swapAccounts`, plus its remaining accounts in order:
    /// cashback accumulator accounts, `pool-v2` when the coin has a creator, then
    /// the buyback fee recipient and its quote account.
    fn swap_instruction_for(
        &self,
        trader: &Trader,
        pool_sell: bool,
        amount_in: u64,
        min_out: u64,
    ) -> Result<Instruction> {
        let program = Pubkey::from_str(AMM_PROGRAM)?;
        let pda = |seeds: &[&[u8]]| Pubkey::find_program_address(seeds, &program).0;
        let pool = &self.pool;
        let side = |mint: &Pubkey| {
            [trader.base, trader.quote]
                .into_iter()
                .find(|side| side.mint == *mint)
                .with_context(|| format!("trader does not hold Pump pool mint {mint}"))
        };
        let (base, quote) = (side(&pool.base_mint)?, side(&pool.quote_mint)?);
        let user_base = ata(&trader.owner, &base.mint, &base.program);
        let user_quote = ata(&trader.owner, &quote.mint, &quote.program);
        // Spread write locks across recipients the way the SDK's random pick does,
        // but deterministically so a replayed snapshot builds the same instruction.
        let pick = |keys: &[Pubkey; 8]| keys[(self.slot % 8) as usize];
        let protocol_fee_recipient = if pool.is_mayhem_mode {
            pick(&self.global.reserved_fee_recipients)
        } else {
            pick(&self.global.protocol_fee_recipients)
        };
        let buyback_fee_recipient = pick(&self.global.buyback_fee_recipients);
        let creator_vault = pda(&[b"creator_vault", pool.coin_creator.as_ref()]);
        let user_volume_accumulator = pda(&[b"user_volume_accumulator", trader.owner.as_ref()]);
        let mut accounts = vec![
            AccountMeta::new(self.address, false),
            AccountMeta::new(trader.owner, true),
            AccountMeta::new_readonly(global_config_address()?, false),
            AccountMeta::new_readonly(pool.base_mint, false),
            AccountMeta::new_readonly(pool.quote_mint, false),
            AccountMeta::new(user_base, false),
            AccountMeta::new(user_quote, false),
            AccountMeta::new(pool.pool_base_token_account, false),
            AccountMeta::new(pool.pool_quote_token_account, false),
            AccountMeta::new_readonly(protocol_fee_recipient, false),
            AccountMeta::new(
                ata(&protocol_fee_recipient, &quote.mint, &quote.program),
                false,
            ),
            AccountMeta::new_readonly(base.program, false),
            AccountMeta::new_readonly(quote.program, false),
            AccountMeta::new_readonly(crate::sol_exec::SYSTEM_PROGRAM, false),
            AccountMeta::new_readonly(crate::sol_exec::ATA_PROGRAM, false),
            AccountMeta::new_readonly(pda(&[b"__event_authority"]), false),
            AccountMeta::new_readonly(program, false),
            AccountMeta::new(ata(&creator_vault, &quote.mint, &quote.program), false),
            AccountMeta::new_readonly(creator_vault, false),
        ];
        if !pool_sell {
            accounts.push(AccountMeta::new_readonly(
                pda(&[b"global_volume_accumulator"]),
                false,
            ));
            accounts.push(AccountMeta::new(user_volume_accumulator, false));
        }
        accounts.push(AccountMeta::new_readonly(fee_config_address()?, false));
        accounts.push(AccountMeta::new_readonly(
            Pubkey::from_str(FEE_PROGRAM)?,
            false,
        ));
        if pool.is_cashback_coin {
            accounts.push(AccountMeta::new(
                ata(&user_volume_accumulator, &quote.mint, &quote.program),
                false,
            ));
            if pool_sell {
                accounts.push(AccountMeta::new(user_volume_accumulator, false));
            }
        }
        if pool.coin_creator != Pubkey::default() {
            accounts.push(AccountMeta::new_readonly(
                pda(&[b"pool-v2", pool.base_mint.as_ref()]),
                false,
            ));
        }
        accounts.push(AccountMeta::new_readonly(buyback_fee_recipient, false));
        accounts.push(AccountMeta::new(
            ata(&buyback_fee_recipient, &quote.mint, &quote.program),
            false,
        ));

        let mut data = if pool_sell { SELL } else { BUY_EXACT_QUOTE_IN }.to_vec();
        data.extend_from_slice(&amount_in.to_le_bytes());
        data.extend_from_slice(&min_out.to_le_bytes());
        if !pool_sell {
            // track_volume: OptionBool(true), as the SDK passes.
            data.push(1);
        }
        Ok(Instruction {
            program_id: program,
            accounts,
            data,
        })
    }
}

impl PoolQuoter for PumpPoolState {
    fn venue(&self) -> &'static str {
        "pump_amm"
    }

    fn pool_address(&self) -> String {
        self.address.to_string()
    }

    fn quote_exact_in(&self, base_to_quote: bool, amount_in: u64) -> Option<u64> {
        let fees = self.fees?;
        // Pool "sell" = pool base in; map the pair's direction onto the pool's.
        let pool_sell = base_to_quote == self.pair_base_is_pool_base;
        if pool_sell {
            if self.sell_disabled {
                return None;
            }
            sell_base_in(
                amount_in,
                self.base_reserve,
                self.effective_quote,
                self.quote_vault,
                fees,
            )
        } else {
            if self.buy_disabled {
                return None;
            }
            buy_quote_in(amount_in, self.base_reserve, self.effective_quote, fees)
        }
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
        let pool_sell = base_to_quote == self.pair_base_is_pool_base;
        self.swap_instruction_for(trader, pool_sell, amount_in, min_out)
    }
}

fn token_amount(data: &[u8]) -> Option<u128> {
    Reader(data).u64(64).map(u128::from)
}

impl RpcClient {
    /// Reads a pool and everything its price depends on in one `getMultipleAccounts`
    /// call, so reserves, supply and fee config share a slot.
    pub async fn load_pump_pool(
        &self,
        address: Pubkey,
        pair_base_mint: &Pubkey,
    ) -> Result<PumpPoolState> {
        let first = self.get_multiple_accounts(&[address], None).await?;
        let pool_account = first.accounts[0]
            .as_ref()
            .context("Pump pool account not found")?;
        ensure!(
            pool_account.owner == Pubkey::from_str(AMM_PROGRAM)?,
            "account is not owned by the Pump AMM program"
        );
        let pool = decode_pool(&pool_account.data)?;
        let keys = [
            address,
            pool.pool_base_token_account,
            pool.pool_quote_token_account,
            pool.base_mint,
            global_config_address()?,
            fee_config_address()?,
        ];
        let batch = self.get_multiple_accounts(&keys, None).await?;
        let account = |index: usize| {
            batch.accounts[index]
                .as_ref()
                .with_context(|| format!("account {} missing", keys[index]))
        };
        let pool = decode_pool(&account(0)?.data)?;
        let base_reserve = token_amount(&account(1)?.data).context("base vault")?;
        let quote_vault = token_amount(&account(2)?.data).context("quote vault")?;
        let mint = account(3)?;
        let global = decode_global_config(&account(4)?.data)?;
        let fee_config = decode_fee_config(&account(5)?.data)?;
        let effective_quote =
            u128::try_from(i128::try_from(quote_vault)? + pool.virtual_quote_reserves)
                .context("effective quote reserve is negative")?;
        let supply = if pool.is_mayhem_mode {
            MAYHEM_SUPPLY
        } else {
            u128::from(Reader(&mint.data).u64(36).context("mint supply")?)
        };
        let market_cap = if base_reserve == 0 {
            0
        } else {
            effective_quote * supply / base_reserve
        };
        let canonical = pool.creator == pump_pool_authority(&pool.base_mint)?;
        // Token-2022 transfer fees are not modelled by the SDK; refuse to price such mints.
        let token_2022_with_extensions =
            mint.owner == Pubkey::from_str(TOKEN_2022_PROGRAM)? && mint.data.len() > 82;
        let fees = if token_2022_with_extensions {
            None
        } else {
            effective_fees(&fee_config, &global, &pool, canonical, market_cap)
        };
        let pair_base_is_pool_base = pool.base_mint == *pair_base_mint;
        ensure!(
            pair_base_is_pool_base || pool.quote_mint == *pair_base_mint,
            "Pump pool {address} does not trade {pair_base_mint}"
        );
        Ok(PumpPoolState {
            address,
            base_reserve,
            quote_vault,
            effective_quote,
            fees,
            buy_disabled: global.disable_flags & (1 << 3) != 0,
            sell_disabled: global.disable_flags & (1 << 4) != 0,
            pair_base_is_pool_base,
            pool,
            global,
            slot: batch.slot,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Live canonical pool 2cWGVh… (8gxRe…pump / WSOL) on 2026-09-30, tier 0 fees.
    const B: u128 = 835_385_077_172_485;
    const Q: u128 = 44_862_424_358;
    const TIER0: Fees = Fees {
        lp_bps: 2,
        protocol_bps: 93,
        creator_bps: 30,
    };

    #[test]
    fn sell_matches_the_sdk_and_on_chain_event_math() {
        // out 53,638,480; lp 10,728; protocol 498,838; creator 160,916.
        assert_eq!(
            sell_base_in(1_000_000_000_000, B, Q, Q, TIER0),
            Some(52_967_998)
        );
    }

    #[test]
    fn buy_exact_quote_in_matches_the_sdk() {
        assert_eq!(
            buy_quote_in(1_000_000_000, B, Q, TIER0),
            Some(17_994_989_393_800)
        );
    }

    #[test]
    fn sell_refuses_to_drain_more_than_the_real_vault() {
        // Virtual quote inflates the curve, but the vault must cover out - lp.
        assert_eq!(sell_base_in(1_000_000_000_000, B, Q, 1_000, TIER0), None);
    }

    fn tier(threshold: u128, lp: u64) -> FeeTier {
        FeeTier {
            threshold,
            fees: Fees {
                lp_bps: lp,
                protocol_bps: 0,
                creator_bps: 0,
            },
        }
    }

    #[test]
    fn tier_selection_follows_calculate_fee_tier() {
        let tiers = vec![tier(100, 1), tier(420, 2), tier(1_470, 3)];
        assert_eq!(
            fee_tier(&tiers, 0).unwrap().lp_bps,
            1,
            "below the first threshold → first tier"
        );
        assert_eq!(fee_tier(&tiers, 419).unwrap().lp_bps, 1);
        assert_eq!(
            fee_tier(&tiers, 420).unwrap().lp_bps,
            2,
            "threshold is inclusive"
        );
        assert_eq!(fee_tier(&tiers, 10_000).unwrap().lp_bps, 3);
        assert_eq!(fee_tier(&[], 10), None);
    }

    fn pool_with(quote_mint: &str, coin_creator: Pubkey, creator_fee_bps: u64) -> PoolAccount {
        PoolAccount {
            creator: Pubkey::default(),
            base_mint: Pubkey::new_unique(),
            quote_mint: Pubkey::from_str(quote_mint).unwrap(),
            pool_base_token_account: Pubkey::default(),
            pool_quote_token_account: Pubkey::default(),
            coin_creator,
            is_mayhem_mode: false,
            is_cashback_coin: false,
            virtual_quote_reserves: 0,
            creator_fee_bps,
        }
    }

    fn fee_config() -> FeeConfig {
        let fees = |lp| Fees {
            lp_bps: lp,
            protocol_bps: 5,
            creator_bps: 5,
        };
        FeeConfig {
            flat_fees: fees(25),
            fee_tiers: vec![FeeTier {
                threshold: 0,
                fees: fees(2),
            }],
            stable_fee_tiers: vec![FeeTier {
                threshold: 0,
                fees: fees(3),
            }],
            exotic_flat_fees: fees(20),
        }
    }

    #[test]
    fn schedule_depends_on_canonical_status_and_quote_mint() {
        let global = GlobalConfig {
            disable_flags: 0,
            creator_fee_configurable: false,
            ..GlobalConfig::default()
        };
        let creator = Pubkey::new_unique();
        let lp = |quote, canonical| {
            effective_fees(
                &fee_config(),
                &global,
                &pool_with(quote, creator, 0),
                canonical,
                0,
            )
            .unwrap()
            .lp_bps
        };
        assert_eq!(lp(WSOL, false), 25, "non-canonical → flat fees");
        assert_eq!(lp(WSOL, true), 2, "canonical SOL quote → fee tiers");
        assert_eq!(lp(USDC, true), 3, "canonical USDC quote → stable tiers");
        assert_eq!(
            lp(TOKEN_2022_PROGRAM, true),
            20,
            "other quote → exotic flat fees"
        );
    }

    #[test]
    fn creator_fee_overrides_and_zero_creator() {
        let configurable = GlobalConfig {
            disable_flags: 0,
            creator_fee_configurable: true,
            ..GlobalConfig::default()
        };
        let creator = Pubkey::new_unique();
        let with_override = effective_fees(
            &fee_config(),
            &configurable,
            &pool_with(WSOL, creator, 77),
            true,
            0,
        )
        .unwrap();
        assert_eq!(
            with_override.creator_bps, 77,
            "per-pool creator fee replaces the tier's"
        );
        let no_creator = effective_fees(
            &fee_config(),
            &configurable,
            &pool_with(WSOL, Pubkey::default(), 77),
            true,
            0,
        )
        .unwrap();
        assert_eq!(
            no_creator.creator_bps, 0,
            "no coin creator → no creator fee"
        );
    }

    #[test]
    fn decodes_fee_config_tiers_and_gated_trailing_fields() {
        let mut data = FEE_CONFIG_DISCRIMINATOR.to_vec();
        data.push(255); // bump
        data.extend([0; 32]); // admin
        for value in [25_u64, 5, 0] {
            data.extend(value.to_le_bytes());
        }
        data.extend(2_u32.to_le_bytes());
        for (threshold, lp) in [(0_u128, 2_u64), (420_000_000_000, 20)] {
            data.extend(threshold.to_le_bytes());
            for value in [lp, 5, 30] {
                data.extend(value.to_le_bytes());
            }
        }
        let short = decode_fee_config(&data).unwrap();
        assert_eq!(
            short.flat_fees,
            Fees {
                lp_bps: 25,
                protocol_bps: 5,
                creator_bps: 0
            }
        );
        assert_eq!(short.fee_tiers[1].threshold, 420_000_000_000);
        assert!(short.stable_fee_tiers.is_empty(), "pre-stable account size");

        data.extend(1_u32.to_le_bytes());
        data.extend(0_u128.to_le_bytes());
        for value in [3_u64, 5, 5] {
            data.extend(value.to_le_bytes());
        }
        for value in [20_u64, 5, 5] {
            data.extend(value.to_le_bytes());
        }
        data.resize(FEE_CONFIG_WITH_EXOTIC_FEES, 0);
        let full = decode_fee_config(&data).unwrap();
        assert_eq!(full.stable_fee_tiers[0].fees.lp_bps, 3);
        assert_eq!(full.exotic_flat_fees.lp_bps, 20);
    }

    #[test]
    fn derives_the_documented_program_addresses() {
        assert_eq!(
            global_config_address().unwrap().to_string(),
            "ADyA8hdefvWN2dbGGWFotbzWxrAvLW83WG6QCVXvJKqw"
        );
        assert_eq!(
            fee_config_address().unwrap().to_string(),
            "5PHirr8joyTMp9JMm6nW7hNDVyEYdkzDqazxPD7RaTjx"
        );
        let mint = Pubkey::from_str("8gxReuKB7fg5P7GjB8UBE2saWBccSEM2DATbEcnUpump").unwrap();
        assert_eq!(
            pump_pool_authority(&mint).unwrap().to_string(),
            "nwonQqCbYN9HAJhak1KH767FmxJXMouDDmWyebCvMwX"
        );
        assert_eq!(
            canonical_pool(&mint).unwrap().to_string(),
            "2cWGVhRAo7SF6BtaNuivDSPCncGnEfLWwMPrKk5ikeXk"
        );
    }
}
