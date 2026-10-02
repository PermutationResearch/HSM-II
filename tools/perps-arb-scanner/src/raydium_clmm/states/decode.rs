//! Byte-exact decoders for the Raydium CLMM accounts a swap reads.
//!
//! Every decoder walks the upstream struct fields in declaration order with a
//! cursor, so the offsets are those of the `#[repr(C, packed)]` (zero-copy) or
//! Borsh (`AmmConfig`) layout by construction; the final cursor position is then
//! checked against the upstream `LEN`. Accounts must carry the Anchor
//! discriminator `sha256("account:<Name>")[..8]`.

use super::*;
use anyhow::{ensure, Context, Result};
use solana_sdk::{hash::hash, pubkey::Pubkey};

pub fn discriminator(account_name: &str) -> [u8; 8] {
    let digest = hash(format!("account:{account_name}").as_bytes());
    digest.to_bytes()[..8].try_into().expect("8 bytes")
}

struct Cursor<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(data: &'a [u8], account_name: &str, len: usize) -> Result<Self> {
        ensure!(
            data.len() >= len,
            "{account_name} account is {} bytes, expected {len}",
            data.len()
        );
        ensure!(
            data[..8] == discriminator(account_name),
            "account is not a Raydium CLMM {account_name}"
        );
        Ok(Self { data, pos: 8 })
    }

    fn take<const N: usize>(&mut self) -> Result<[u8; N]> {
        let bytes = self
            .data
            .get(self.pos..self.pos + N)
            .context("account data too short")?;
        self.pos += N;
        Ok(bytes.try_into().expect("slice of N bytes"))
    }
    fn u8(&mut self) -> Result<u8> {
        Ok(self.take::<1>()?[0])
    }
    fn u16(&mut self) -> Result<u16> {
        Ok(u16::from_le_bytes(self.take()?))
    }
    fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.take()?))
    }
    fn i32(&mut self) -> Result<i32> {
        Ok(i32::from_le_bytes(self.take()?))
    }
    fn u64(&mut self) -> Result<u64> {
        Ok(u64::from_le_bytes(self.take()?))
    }
    fn u128(&mut self) -> Result<u128> {
        Ok(u128::from_le_bytes(self.take()?))
    }
    fn i128(&mut self) -> Result<i128> {
        Ok(i128::from_le_bytes(self.take()?))
    }
    fn pubkey(&mut self) -> Result<Pubkey> {
        Ok(Pubkey::new_from_array(self.take()?))
    }
    fn u64s<const N: usize>(&mut self) -> Result<[u64; N]> {
        let mut out = [0u64; N];
        for word in &mut out {
            *word = self.u64()?;
        }
        Ok(out)
    }
    fn finish(self, len: usize) -> Result<()> {
        ensure!(
            self.pos == len,
            "decoder consumed {} bytes, layout is {len}",
            self.pos
        );
        Ok(())
    }
}

fn reward_info(c: &mut Cursor) -> Result<RewardInfo> {
    Ok(RewardInfo {
        reward_state: c.u8()?,
        open_time: c.u64()?,
        end_time: c.u64()?,
        last_update_time: c.u64()?,
        emissions_per_second_x64: c.u128()?,
        reward_total_emitted: c.u64()?,
        reward_claimed: c.u64()?,
        token_mint: c.pubkey()?,
        token_vault: c.pubkey()?,
        authority: c.pubkey()?,
        reward_growth_global_x64: c.u128()?,
    })
}

fn dynamic_fee_info(c: &mut Cursor) -> Result<DynamicFeeInfo> {
    Ok(DynamicFeeInfo {
        filter_period: c.u16()?,
        decay_period: c.u16()?,
        reduction_factor: c.u16()?,
        dynamic_fee_control: c.u32()?,
        max_volatility_accumulator: c.u32()?,
        tick_spacing_index_reference: c.i32()?,
        volatility_reference: c.u32()?,
        volatility_accumulator: c.u32()?,
        last_update_timestamp: c.u64()?,
        padding: c.take::<46>()?,
    })
}

pub fn decode_pool_state(data: &[u8]) -> Result<PoolState> {
    let mut c = Cursor::new(data, "PoolState", PoolState::LEN)?;
    let pool = PoolState {
        bump: c.take()?,
        amm_config: c.pubkey()?,
        owner: c.pubkey()?,
        token_mint_0: c.pubkey()?,
        token_mint_1: c.pubkey()?,
        token_vault_0: c.pubkey()?,
        token_vault_1: c.pubkey()?,
        observation_key: c.pubkey()?,
        mint_decimals_0: c.u8()?,
        mint_decimals_1: c.u8()?,
        tick_spacing: c.u16()?,
        liquidity: c.u128()?,
        sqrt_price_x64: c.u128()?,
        tick_current: c.i32()?,
        padding3: c.u16()?,
        padding4: c.u16()?,
        fee_growth_global_0_x64: c.u128()?,
        fee_growth_global_1_x64: c.u128()?,
        protocol_fees_token_0: c.u64()?,
        protocol_fees_token_1: c.u64()?,
        padding5: [c.u128()?, c.u128()?, c.u128()?, c.u128()?],
        status: c.u8()?,
        fee_on: c.u8()?,
        seed_index: c.take()?,
        padding: c.take()?,
        reward_infos: [
            reward_info(&mut c)?,
            reward_info(&mut c)?,
            reward_info(&mut c)?,
        ],
        tick_array_bitmap: c.u64s()?,
        padding6: c.u64s()?,
        fund_fees_token_0: c.u64()?,
        fund_fees_token_1: c.u64()?,
        open_time: c.u64()?,
        recent_epoch: c.u64()?,
        dynamic_fee_info: dynamic_fee_info(&mut c)?,
        padding1: c.u64s()?,
        padding2: c.u64s()?,
    };
    c.finish(PoolState::LEN)?;
    Ok(pool)
}

pub fn decode_amm_config(data: &[u8]) -> Result<AmmConfig> {
    let mut c = Cursor::new(data, "AmmConfig", AmmConfig::LEN)?;
    let config = AmmConfig {
        bump: c.u8()?,
        index: c.u16()?,
        owner: c.pubkey()?,
        protocol_fee_rate: c.u32()?,
        trade_fee_rate: c.u32()?,
        tick_spacing: c.u16()?,
        fund_fee_rate: c.u32()?,
        padding_u32: c.u32()?,
        fund_owner: c.pubkey()?,
        padding: c.u64s()?,
    };
    c.finish(AmmConfig::LEN)?;
    Ok(config)
}

fn tick_state(c: &mut Cursor) -> Result<TickState> {
    Ok(TickState {
        tick: c.i32()?,
        liquidity_net: c.i128()?,
        liquidity_gross: c.u128()?,
        fee_growth_outside_0_x64: c.u128()?,
        fee_growth_outside_1_x64: c.u128()?,
        reward_growths_outside_x64: [c.u128()?, c.u128()?, c.u128()?],
        order_phase: c.u64()?,
        orders_amount: c.u64()?,
        part_filled_orders_remaining: c.u64()?,
        unfilled_ratio_x64: c.u128()?,
        padding: [c.u32()?, c.u32()?, c.u32()?],
    })
}

pub fn decode_tick_array(data: &[u8]) -> Result<TickArrayState> {
    let mut c = Cursor::new(data, "TickArrayState", TickArrayState::LEN)?;
    let mut array = TickArrayState {
        pool_id: c.pubkey()?,
        start_tick_index: c.i32()?,
        ..TickArrayState::default()
    };
    for tick in array.ticks.iter_mut() {
        *tick = tick_state(&mut c)?;
    }
    array.initialized_tick_count = c.u8()?;
    array.recent_epoch = c.u64()?;
    array.padding = c.take()?;
    // Upstream LEN reserves 115 trailing bytes (8 recent_epoch + 107 padding).
    c.finish(TickArrayState::LEN)?;
    Ok(array)
}

pub fn decode_bitmap_extension(data: &[u8]) -> Result<TickArrayBitmapExtension> {
    let mut c = Cursor::new(
        data,
        "TickArrayBitmapExtension",
        TickArrayBitmapExtension::LEN,
    )?;
    let pool_id = c.pubkey()?;
    let mut positive = [[0u64; 8]; EXTENSION_TICKARRAY_BITMAP_SIZE];
    for bitmap in positive.iter_mut() {
        *bitmap = c.u64s()?;
    }
    let mut negative = [[0u64; 8]; EXTENSION_TICKARRAY_BITMAP_SIZE];
    for bitmap in negative.iter_mut() {
        *bitmap = c.u64s()?;
    }
    c.finish(TickArrayBitmapExtension::LEN)?;
    Ok(TickArrayBitmapExtension {
        pool_id,
        positive_tick_array_bitmap: positive,
        negative_tick_array_bitmap: negative,
    })
}
