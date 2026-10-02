// Vendored from raydium-io/raydium-clmm programs/amm/src/states/tick_array.rs @ ed1eb415.
// See the module docs in ../mod.rs for what changed.

use crate::raydium_clmm::error::ErrorCode;
#[allow(unused_imports)]
use crate::raydium_clmm::error::*;
use crate::raydium_clmm::libraries::U128;
use crate::raydium_clmm::libraries::{
    fixed_point_64, full_math::MulDiv, liquidity_math, tick_math,
};
use crate::raydium_clmm::states::config::FEE_RATE_DENOMINATOR_VALUE;
use crate::raydium_clmm::states::pool::{RewardInfo, REWARD_NUM};
use solana_sdk::pubkey::Pubkey;

pub const TICK_ARRAY_SEED: &str = "tick_array";
pub const TICK_ARRAY_SIZE_USIZE: usize = 60;
pub const TICK_ARRAY_SIZE: i32 = 60;

/// Result of limit order matching
#[derive(Debug, Clone, Copy, Default)]
pub struct LimitOrderMatchResult {
    /// Amount of input tokens consumed by the limit order
    pub amount_in: u64,
    /// Amount of output tokens produced by the limit order
    pub amount_out: u64,
    /// Amount of fee tokens paid by the swap taker
    pub amm_fee_amount: u64,
}

/// Account layout (after the 8-byte discriminator): `#[repr(C, packed)]`, 10,240 bytes total.
#[derive(Clone, Copy)]
pub struct TickArrayState {
    pub pool_id: Pubkey,
    pub start_tick_index: i32,
    pub ticks: [TickState; TICK_ARRAY_SIZE_USIZE],
    pub initialized_tick_count: u8,
    // account update recent epoch
    pub recent_epoch: u64,
    // Unused bytes for future upgrades.
    pub padding: [u8; 107],
}

impl TickArrayState {
    pub const LEN: usize = 8 + 32 + 4 + TickState::LEN * TICK_ARRAY_SIZE_USIZE + 1 + 115;

    pub fn update_initialized_tick_count(&mut self, add: bool) -> Result<()> {
        if add {
            self.initialized_tick_count = self
                .initialized_tick_count
                .checked_add(1)
                .ok_or(ErrorCode::CalculateOverflow)?;
        } else {
            self.initialized_tick_count = self
                .initialized_tick_count
                .checked_sub(1)
                .ok_or(ErrorCode::CalculateOverflow)?;
        }
        Ok(())
    }

    pub fn get_tick_state_mut(
        &mut self,
        tick_index: i32,
        tick_spacing: u16,
    ) -> Result<&mut TickState> {
        let offset_in_array = self.get_tick_offset_in_array(tick_index, tick_spacing)?;
        Ok(&mut self.ticks[offset_in_array])
    }

    pub fn get_tick_state(&self, tick_index: i32, tick_spacing: u16) -> Result<&TickState> {
        let offset_in_array = self.get_tick_offset_in_array(tick_index, tick_spacing)?;
        Ok(&self.ticks[offset_in_array])
    }

    pub fn update_tick_state(
        &mut self,
        tick_index: i32,
        tick_spacing: u16,
        tick_state: TickState,
    ) -> Result<()> {
        let offset_in_array = self.get_tick_offset_in_array(tick_index, tick_spacing)?;
        self.ticks[offset_in_array] = tick_state;
        // Upstream also stamps `recent_epoch = Clock::epoch` here; it never feeds amounts.
        Ok(())
    }

    /// Get tick's offset in current tick array, tick must be include in tick array， otherwise throw an error
    fn get_tick_offset_in_array(self, tick_index: i32, tick_spacing: u16) -> Result<usize> {
        let start_tick_index = TickArrayState::get_array_start_index(tick_index, tick_spacing);
        require_eq!(
            start_tick_index,
            self.start_tick_index,
            ErrorCode::InvalidTickArray
        );
        let offset_in_array =
            ((tick_index - self.start_tick_index) / i32::from(tick_spacing)) as usize;
        Ok(offset_in_array)
    }

    /// Base on swap directioin, return the first initialized tick in the tick array.
    pub fn first_initialized_tick(&mut self, zero_for_one: bool) -> Result<&mut TickState> {
        if zero_for_one {
            self.ticks
                .iter_mut()
                .rev()
                .find(|tick| tick.is_initialized())
                .ok_or_else(|| error!(ErrorCode::InvalidTickArray))
        } else {
            self.ticks
                .iter_mut()
                .find(|tick| tick.is_initialized())
                .ok_or_else(|| error!(ErrorCode::InvalidTickArray))
        }
    }

    /// Get next initialized tick in tick array, `current_tick_index` can be any tick index, in other words, `current_tick_index` not exactly a point in the tickarray,
    /// and current_tick_index % tick_spacing maybe not equal zero.
    /// If price move to left tick <= current_tick_index, or to right tick > current_tick_index
    pub fn next_initialized_tick(
        &mut self,
        current_tick_index: i32,
        tick_spacing: u16,
        zero_for_one: bool,
    ) -> Result<Option<&mut TickState>> {
        let current_tick_array_start_index =
            TickArrayState::get_array_start_index(current_tick_index, tick_spacing);
        if current_tick_array_start_index != self.start_tick_index {
            return Ok(None);
        }
        let offset_in_array =
            (current_tick_index - self.start_tick_index) / i32::from(tick_spacing);

        let found_index = if zero_for_one {
            (0..=offset_in_array)
                .rev()
                .find(|&i| self.ticks[i as usize].is_initialized())
        } else {
            ((offset_in_array + 1)..TICK_ARRAY_SIZE)
                .find(|&i| self.ticks[i as usize].is_initialized())
        };
        Ok(found_index.map(|i| &mut self.ticks[i as usize]))
    }

    /// Base on swap directioin, return the next tick array start index.
    pub fn next_tick_arrary_start_index(&self, tick_spacing: u16, zero_for_one: bool) -> i32 {
        let ticks_in_array = TICK_ARRAY_SIZE * i32::from(tick_spacing);
        if zero_for_one {
            self.start_tick_index - ticks_in_array
        } else {
            self.start_tick_index + ticks_in_array
        }
    }

    /// Input an arbitrary tick_index, output the start_index of the tick_array it sits on
    pub fn get_array_start_index(tick_index: i32, tick_spacing: u16) -> i32 {
        let ticks_in_array = TickArrayState::tick_count(tick_spacing);
        let mut start = tick_index / ticks_in_array;
        if tick_index < 0 && tick_index % ticks_in_array != 0 {
            start = start - 1
        }
        start * ticks_in_array
    }

    pub fn check_is_valid_start_index(tick_index: i32, tick_spacing: u16) -> bool {
        if TickState::check_is_out_of_boundary(tick_index) {
            if tick_index > tick_math::MAX_TICK {
                return false;
            }
            let min_start_index =
                TickArrayState::get_array_start_index(tick_math::MIN_TICK, tick_spacing);
            return tick_index == min_start_index;
        }
        tick_index % TickArrayState::tick_count(tick_spacing) == 0
    }

    pub fn tick_count(tick_spacing: u16) -> i32 {
        TICK_ARRAY_SIZE * i32::from(tick_spacing)
    }
}

impl Default for TickArrayState {
    #[inline]
    fn default() -> TickArrayState {
        TickArrayState {
            pool_id: Pubkey::default(),
            ticks: [TickState::default(); TICK_ARRAY_SIZE_USIZE],
            start_tick_index: 0,
            initialized_tick_count: 0,
            recent_epoch: 0,
            padding: [0; 107],
        }
    }
}

/// `#[repr(C, packed)]`, 168 bytes.
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct TickState {
    pub tick: i32,
    /// Amount of net liquidity added (subtracted) when tick is crossed from left to right (right to left)
    pub liquidity_net: i128,
    /// The total position liquidity that references this tick
    pub liquidity_gross: u128,

    /// Fee growth per unit of liquidity on the _other_ side of this tick (relative to the current tick)
    /// only has relative meaning, not absolute — the value depends on when the tick is initialized
    pub fee_growth_outside_0_x64: u128,
    pub fee_growth_outside_1_x64: u128,

    /// Reward growth per unit of liquidity like fee, array of Q64.64
    pub reward_growths_outside_x64: [u128; REWARD_NUM],

    // Limit order related fields
    /// Order phase of the tick, used as a FIFO cohort index for limit orders
    pub order_phase: u64,
    /// The amount of limit orders that have never been matched,
    /// only counts newly opened orders, not partially filled ones
    pub orders_amount: u64,
    /// Remaining part filled orders amount
    pub part_filled_orders_remaining: u64,
    /// Cumulative unfilled ratio for the current part-filled cohort (Q64.64 format).
    /// Starts at Q64(1) when a new cohort forms, multiplied down as fills occur.
    pub unfilled_ratio_x64: u128,
    pub padding: [u32; 3],
}

impl TickState {
    pub const LEN: usize = 4 + 16 + 16 + 16 + 16 + 16 * REWARD_NUM + 4 * 8 + 16 + 4 * 1;

    pub fn initialize(&mut self, tick: i32, tick_spacing: u16) -> Result<()> {
        if TickState::check_is_out_of_boundary(tick) {
            return err!(ErrorCode::InvalidTickIndex);
        }
        require!(
            tick % i32::from(tick_spacing) == 0,
            ErrorCode::TickAndSpacingNotMatch
        );
        self.tick = tick;
        Ok(())
    }
    /// Updates a tick and returns true if the tick was flipped from initialized to uninitialized
    pub fn update(
        &mut self,
        tick_current: i32,
        liquidity_delta: i128,
        fee_growth_global_0_x64: u128,
        fee_growth_global_1_x64: u128,
        upper: bool,
        reward_infos: &[RewardInfo; REWARD_NUM],
    ) -> Result<bool> {
        let liquidity_gross_before = self.liquidity_gross;
        let liquidity_gross_after =
            liquidity_math::add_delta(liquidity_gross_before, liquidity_delta)?;

        // Either liquidity_gross_after becomes 0 (uninitialized) XOR liquidity_gross_before
        // was zero (initialized), and there are no unfilled limit orders
        let no_unfilled_orders = self.limit_order_unfilled_amount()? == 0;
        let flipped =
            ((liquidity_gross_after == 0) != (liquidity_gross_before == 0)) && no_unfilled_orders;
        if liquidity_gross_before == 0 {
            // by convention, we assume that all growth before a tick was initialized happened _below_ the tick
            if self.tick <= tick_current {
                self.fee_growth_outside_0_x64 = fee_growth_global_0_x64;
                self.fee_growth_outside_1_x64 = fee_growth_global_1_x64;
                self.reward_growths_outside_x64 = RewardInfo::get_reward_growths(reward_infos);
            }
        }

        self.liquidity_gross = liquidity_gross_after;

        // when the lower (upper) tick is crossed left to right (right to left),
        // liquidity must be added (removed)
        self.liquidity_net = if upper {
            self.liquidity_net.checked_sub(liquidity_delta)
        } else {
            self.liquidity_net.checked_add(liquidity_delta)
        }
        .ok_or(ErrorCode::CalculateOverflow)?;
        Ok(flipped)
    }

    /// Transitions to the current tick as needed by price movement, returning the amount of liquidity
    /// added (subtracted) when tick is crossed from left to right (right to left)
    pub fn cross(
        &mut self,
        fee_growth_global_0_x64: u128,
        fee_growth_global_1_x64: u128,
        reward_infos: &[RewardInfo; REWARD_NUM],
    ) -> i128 {
        self.fee_growth_outside_0_x64 =
            fee_growth_global_0_x64.wrapping_sub(self.fee_growth_outside_0_x64);
        self.fee_growth_outside_1_x64 =
            fee_growth_global_1_x64.wrapping_sub(self.fee_growth_outside_1_x64);

        for i in 0..REWARD_NUM {
            if !reward_infos[i].initialized() {
                continue;
            }

            self.reward_growths_outside_x64[i] = reward_infos[i]
                .reward_growth_global_x64
                .wrapping_sub(self.reward_growths_outside_x64[i]);
        }

        self.liquidity_net
    }

    pub fn clear(&mut self) {
        self.liquidity_net = 0;
        self.liquidity_gross = 0;
        self.fee_growth_outside_0_x64 = 0;
        self.fee_growth_outside_1_x64 = 0;
        self.reward_growths_outside_x64 = [0; REWARD_NUM];
    }

    pub fn is_initialized(&self) -> bool {
        self.has_liquidity() || self.has_limit_orders()
    }

    pub fn has_limit_orders(&self) -> bool {
        self.orders_amount > 0 || self.part_filled_orders_remaining > 0
    }

    pub fn has_liquidity(&self) -> bool {
        self.liquidity_gross > 0
    }

    /// Get the output amount of a limit order
    /// amount_in: the amount of the input token
    /// zero_for_one: the direction of the input token
    /// output amount is rounded down
    pub fn get_limit_order_output(amount_in: u64, tick: i32, zero_for_one: bool) -> Result<u64> {
        let token_0_price_x64 = tick_math::get_price_at_tick(tick, !zero_for_one)?;
        let output_amount =
            Self::get_limit_order_output_with_price(amount_in, token_0_price_x64, zero_for_one)?;
        if output_amount > U128::from(u64::MAX) {
            return err!(ErrorCode::CalculateOverflow);
        }
        Ok(output_amount.as_u64())
    }

    /// [`get_limit_order_output`] with a caller-provided `token_0_price_x64`.
    /// `token_0_price_x64` must equal `get_price_at_tick(tick, !zero_for_one)`.
    fn get_limit_order_output_with_price(
        amount_in: u64,
        token_0_price_x64: U128,
        zero_for_one: bool,
    ) -> Result<U128> {
        let output_amount = if zero_for_one {
            // Convert token0 amount to token1 amount using token0 price
            // token1_amount = token0_amount * token_0_price_x64 / 2^64
            U128::from(amount_in).mul_div_floor(token_0_price_x64, U128::from(fixed_point_64::Q64))
        } else {
            // Convert token1 amount to token0 amount using token1 price (1/token_0_price_x64)
            // token0_amount = token1_amount * 2^64 / token_0_price_x64
            U128::from(amount_in).mul_div_floor(U128::from(fixed_point_64::Q64), token_0_price_x64)
        }
        .ok_or(ErrorCode::CalculateOverflow)?;
        Ok(output_amount)
    }

    /// Given the output amount from a limit order, calculate the required input token amount
    /// the direction of the limit order is always opposite to the direction of the swap
    /// amount_out: the amount of the output token(limit order token)
    /// zero_for_one: the direction of the limit order
    /// input amount is rounded up
    #[cfg(test)]
    pub fn get_limit_order_input(amount_out: u64, tick: i32, zero_for_one: bool) -> Result<u64> {
        let token_0_price_x64 = tick_math::get_price_at_tick(tick, zero_for_one)?;
        Self::get_limit_order_input_with_price(amount_out, token_0_price_x64, zero_for_one)
    }

    /// [`get_limit_order_input`] with a caller-provided `token_0_price_x64`.
    /// `token_0_price_x64` must equal `get_price_at_tick(tick, zero_for_one)`.
    pub fn get_limit_order_input_with_price(
        amount_out: u64,
        token_0_price_x64: U128,
        zero_for_one: bool,
    ) -> Result<u64> {
        let amount_in = if zero_for_one {
            // token1_consumed = token0_executed * token_0_price_x64 / 2^64
            U128::from(amount_out)
                .mul_div_ceil(token_0_price_x64, U128::from(fixed_point_64::Q64))
                .ok_or(ErrorCode::CalculateOverflow)?
        } else {
            // token0_consumed = token1_executed * 2^64 / token_0_price_x64
            U128::from(amount_out)
                .mul_div_ceil(U128::from(fixed_point_64::Q64), token_0_price_x64)
                .ok_or(ErrorCode::CalculateOverflow)?
        };
        // Checked downcast: an overflowing input means the trade would require
        // more than u64::MAX input tokens — physically impossible since token
        // balances are u64 — so return an error rather than panicking.
        if amount_in > U128::from(u64::MAX) {
            return err!(ErrorCode::CalculateOverflow);
        }
        Ok(amount_in.as_u64())
    }

    pub fn limit_order_unfilled_amount(&self) -> Result<u64> {
        let total_unfilled_amount = self
            .orders_amount
            .checked_add(self.part_filled_orders_remaining)
            .ok_or(ErrorCode::CalculateOverflow)?;
        Ok(total_unfilled_amount)
    }

    #[cfg(test)]
    pub fn match_limit_order(
        &mut self,
        swap_amount: u64,
        swap_direction_zero_for_one: bool,
        is_base_input: bool,
        fee_rate: u32,
        is_fee_on_input: bool,
    ) -> Result<LimitOrderMatchResult> {
        let sqrt_price_x64 = tick_math::get_sqrt_price_at_tick(self.tick)?;
        self.match_limit_order_with_sqrt_price(
            swap_amount,
            swap_direction_zero_for_one,
            is_base_input,
            fee_rate,
            is_fee_on_input,
            sqrt_price_x64,
        )
    }

    pub fn match_limit_order_with_sqrt_price(
        &mut self,
        swap_amount: u64,
        swap_direction_zero_for_one: bool,
        is_base_input: bool,
        fee_rate: u32,
        is_fee_on_input: bool,
        sqrt_price_x64: u128,
    ) -> Result<LimitOrderMatchResult> {
        let mut result = LimitOrderMatchResult::default();

        let total_unfilled_amount = self.limit_order_unfilled_amount()?;
        if swap_amount == 0 || total_unfilled_amount == 0 {
            return Ok(result);
        }

        let token_0_price_x64 =
            tick_math::get_price_from_sqrt_price(sqrt_price_x64, !swap_direction_zero_for_one)?;

        if is_base_input {
            // Assume the input amount can be fully consumed, calculate the amount of limit order tokens matched
            if is_fee_on_input {
                result.amm_fee_amount = swap_amount
                    .mul_div_ceil((fee_rate).into(), u64::from(FEE_RATE_DENOMINATOR_VALUE))
                    .ok_or(ErrorCode::CalculateOverflow)?;
                result.amount_in = swap_amount - result.amm_fee_amount;
            } else {
                result.amount_in = swap_amount;
            }
            let matched_output = TickState::get_limit_order_output_with_price(
                result.amount_in,
                token_0_price_x64,
                swap_direction_zero_for_one,
            )?;
            // If the amount of limit order tokens matched is greater than the total unfilled amount,
            // it means the input cannot be fully consumed, so recalculate the input and output amounts
            if matched_output > U128::from(total_unfilled_amount) {
                result.amount_out = total_unfilled_amount;
                result.amount_in = TickState::get_limit_order_input_with_price(
                    total_unfilled_amount,
                    token_0_price_x64,
                    !swap_direction_zero_for_one,
                )?;
                if is_fee_on_input {
                    result.amm_fee_amount = result
                        .amount_in
                        .mul_div_ceil(
                            (fee_rate).into(),
                            u64::from(FEE_RATE_DENOMINATOR_VALUE - fee_rate),
                        )
                        .ok_or(ErrorCode::CalculateOverflow)?;
                }
                // Fee from output will be calculated at the end
            } else {
                result.amount_out = matched_output.as_u64();
            }
        } else {
            // swap_amount is the desired net output (after fee deduction if fee is from output)
            let net_output = swap_amount.min(total_unfilled_amount);
            result.amount_out = if is_fee_on_input {
                net_output
            } else {
                // total_output = net_output / (1 - fee_rate / FEE_RATE_DENOMINATOR)
                net_output
                    .mul_div_ceil(
                        u64::from(FEE_RATE_DENOMINATOR_VALUE).into(),
                        (FEE_RATE_DENOMINATOR_VALUE - fee_rate).into(),
                    )
                    .ok_or(ErrorCode::CalculateOverflow)?
                    .min(total_unfilled_amount)
            };
            result.amount_in = TickState::get_limit_order_input_with_price(
                result.amount_out,
                token_0_price_x64,
                !swap_direction_zero_for_one,
            )?;
            if is_fee_on_input {
                result.amm_fee_amount = result
                    .amount_in
                    .mul_div_ceil(
                        (fee_rate).into(),
                        u64::from(FEE_RATE_DENOMINATOR_VALUE - fee_rate),
                    )
                    .ok_or(ErrorCode::CalculateOverflow)?;
            }
            // Fee from output will be calculated at the end
        }

        let mut consume_from_part_remaining = 0;
        // Consume part_filled_orders_remaining first (FIFO priority)
        if self.part_filled_orders_remaining > 0 {
            consume_from_part_remaining = self.part_filled_orders_remaining.min(result.amount_out);
            // Update unfilled_ratio: ratio *= (remaining - consumed) / remaining
            if consume_from_part_remaining > 0 {
                self.unfilled_ratio_x64 = U128::from(self.unfilled_ratio_x64)
                    .mul_div_floor(
                        U128::from(self.part_filled_orders_remaining - consume_from_part_remaining),
                        U128::from(self.part_filled_orders_remaining),
                    )
                    .ok_or(ErrorCode::CalculateOverflow)?
                    .as_u128();
            }
            self.part_filled_orders_remaining = self
                .part_filled_orders_remaining
                .saturating_sub(consume_from_part_remaining);
        }
        let amount_out_continue_to_consume = result
            .amount_out
            .saturating_sub(consume_from_part_remaining);

        // If there is still more to consume, consume from orders_amount
        if amount_out_continue_to_consume > 0 {
            require_eq!(self.part_filled_orders_remaining, 0);
            require_gte!(
                self.orders_amount,
                amount_out_continue_to_consume,
                ErrorCode::InvalidLimitOrderAmount
            );
            // Order phase increases when consuming from orders_amount
            self.order_phase = self.order_phase.saturating_add(1);

            // Reset unfilled_ratio for new phase, then update for consumption
            self.unfilled_ratio_x64 = U128::from(fixed_point_64::Q64)
                .mul_div_floor(
                    U128::from(self.orders_amount - amount_out_continue_to_consume),
                    U128::from(self.orders_amount),
                )
                .ok_or(ErrorCode::CalculateOverflow)?
                .as_u128();

            // Move remaining orders_amount to part_filled_orders_remaining
            self.part_filled_orders_remaining = self.orders_amount - amount_out_continue_to_consume;
            self.orders_amount = 0;
        }
        // Calculate fee and deduct from output if fee is from output (after limit order consumption calculation)
        // Limit order consumption calculation needs gross output, so we calculate and deduct fee at the end
        if !is_fee_on_input {
            result.amm_fee_amount = result
                .amount_out
                .mul_div_ceil((fee_rate).into(), u64::from(FEE_RATE_DENOMINATOR_VALUE))
                .ok_or(ErrorCode::CalculateOverflow)?;
            // Deduct fee from output: user receives net output
            result.amount_out = result
                .amount_out
                .checked_sub(result.amm_fee_amount)
                .ok_or(ErrorCode::CalculateOverflow)?;
        }
        Ok(result)
    }

    /// Common checks for a valid tick input.
    /// A tick is valid if it lies within tick boundaries
    pub fn check_is_out_of_boundary(tick: i32) -> bool {
        tick < tick_math::MIN_TICK || tick > tick_math::MAX_TICK
    }
}

// Calculates the fee growths inside of tick_lower and tick_upper based on their positions relative to tick_current.
/// `fee_growth_inside = fee_growth_global - fee_growth_below(lower) - fee_growth_above(upper)`
///
pub fn get_fee_growth_inside(
    tick_lower: &TickState,
    tick_upper: &TickState,
    tick_current: i32,
    fee_growth_global_0_x64: u128,
    fee_growth_global_1_x64: u128,
) -> (u128, u128) {
    // calculate fee growth below
    let (fee_growth_below_0_x64, fee_growth_below_1_x64) = if tick_current >= tick_lower.tick {
        (
            tick_lower.fee_growth_outside_0_x64,
            tick_lower.fee_growth_outside_1_x64,
        )
    } else {
        (
            fee_growth_global_0_x64.wrapping_sub(tick_lower.fee_growth_outside_0_x64),
            fee_growth_global_1_x64.wrapping_sub(tick_lower.fee_growth_outside_1_x64),
        )
    };

    // Calculate fee growth above
    let (fee_growth_above_0_x64, fee_growth_above_1_x64) = if tick_current < tick_upper.tick {
        (
            tick_upper.fee_growth_outside_0_x64,
            tick_upper.fee_growth_outside_1_x64,
        )
    } else {
        (
            fee_growth_global_0_x64.wrapping_sub(tick_upper.fee_growth_outside_0_x64),
            fee_growth_global_1_x64.wrapping_sub(tick_upper.fee_growth_outside_1_x64),
        )
    };
    let fee_growth_inside_0_x64 = fee_growth_global_0_x64
        .wrapping_sub(fee_growth_below_0_x64)
        .wrapping_sub(fee_growth_above_0_x64);
    let fee_growth_inside_1_x64 = fee_growth_global_1_x64
        .wrapping_sub(fee_growth_below_1_x64)
        .wrapping_sub(fee_growth_above_1_x64);

    (fee_growth_inside_0_x64, fee_growth_inside_1_x64)
}

// Calculates the reward growths inside of tick_lower and tick_upper based on their positions relative to tick_current.
pub fn get_reward_growths_inside(
    tick_lower: &TickState,
    tick_upper: &TickState,
    tick_current_index: i32,
    reward_infos: &[RewardInfo; REWARD_NUM],
) -> [u128; REWARD_NUM] {
    let mut reward_growths_inside = [0; REWARD_NUM];

    for i in 0..REWARD_NUM {
        if !reward_infos[i].initialized() {
            continue;
        }

        let reward_growths_below = if tick_current_index >= tick_lower.tick {
            tick_lower.reward_growths_outside_x64[i]
        } else {
            reward_infos[i]
                .reward_growth_global_x64
                .wrapping_sub(tick_lower.reward_growths_outside_x64[i])
        };

        let reward_growths_above = if tick_current_index < tick_upper.tick {
            tick_upper.reward_growths_outside_x64[i]
        } else {
            reward_infos[i]
                .reward_growth_global_x64
                .wrapping_sub(tick_upper.reward_growths_outside_x64[i])
        };
        reward_growths_inside[i] = reward_infos[i]
            .reward_growth_global_x64
            .wrapping_sub(reward_growths_below)
            .wrapping_sub(reward_growths_above);
    }

    reward_growths_inside
}

pub fn check_tick_array_start_index(
    tick_array_start_index: i32,
    tick_index: i32,
    tick_spacing: u16,
) -> Result<()> {
    require!(
        tick_index >= tick_math::MIN_TICK,
        ErrorCode::TickLowerOverflow
    );
    require!(
        tick_index <= tick_math::MAX_TICK,
        ErrorCode::TickUpperOverflow
    );
    require_eq!(0, tick_index % i32::from(tick_spacing));
    let expect_start_index = TickArrayState::get_array_start_index(tick_index, tick_spacing);
    require_eq!(tick_array_start_index, expect_start_index);
    Ok(())
}

/// Common checks for valid tick inputs.
///
pub fn check_ticks_order(tick_lower_index: i32, tick_upper_index: i32) -> Result<()> {
    require!(
        tick_lower_index < tick_upper_index,
        ErrorCode::TickInvalidOrder
    );
    Ok(())
}
