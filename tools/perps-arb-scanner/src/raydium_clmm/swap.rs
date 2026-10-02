// `SwapState` is vendored verbatim from raydium-io/raydium-clmm
// programs/amm/src/instructions/swap.rs @ ed1eb415 (L108-498). `swap_internal`
// below keeps upstream's loop line-for-line; only the account plumbing changed:
// tick arrays come from an in-memory map keyed by start index (instead of a
// VecDeque of AccountLoaders popped in caller order), the bitmap extension is a
// value, and the observation/reward updates and final pool write-back are dropped
// because they never change the swapped amounts.

// Upstream style is kept verbatim for diffability.
#![allow(clippy::all)]

use crate::raydium_clmm::error::*;
use crate::raydium_clmm::libraries::{
    big_num::U128, fixed_point_64, full_math::MulDiv, liquidity_math, swap_math, tick_math,
};
use crate::raydium_clmm::states::*;
use std::collections::HashMap;
use std::ops::Neg;

// the top level state of the swap, the results of which are recorded in storage at the end
#[derive(Debug)]
pub struct SwapState {
    // the amount remaining to be swapped in/out of the input/output asset
    pub amount_specified_remaining: u64,
    // the amount already swapped out/in of the output/input asset
    pub amount_calculated: u64,
    // The latest sqrt price of the pool
    pub sqrt_price_x64: u128,
    // the tick associated with the current price
    pub tick: i32,
    // the global fee growth of the token that receives fees this swap (depends on fee_on and zero_for_one)
    pub fee_growth_global_x64: u128,
    // the amount of input token paid as lp fee
    pub lp_fee: u64,
    // the amount of input token paid as protocol fee
    pub protocol_fee: u64,
    // the amount of input token paid as fund fee
    pub fund_fee: u64,
    // the current liquidity in range
    pub liquidity: u128,

    // the sqrt price for the next tick
    pub sqrt_price_next_x64: u128,
    // the next tick to swap to from the current tick in the swap direction
    pub tick_next: i32,

    // The tick spacing of the pool, used to group ticks for dynamic fee calculation
    pub tick_spacing: u16,
    // The base fee rate (static component) of the pool
    pub base_fee_rate: u32,
    // The current tick spacing index, representing which tick group the current price belongs to.
    // This is used to track volatility for dynamic fee calculation.
    pub tick_spacing_index: i32,
    // Dynamic fee configuration and state, including volatility accumulator and reference data.
    // None if dynamic fee is not enabled for this pool.
    pub dynamic_fee_info: Option<DynamicFeeInfo>,
}

impl SwapState {
    pub fn new(
        pool_state: &PoolState,
        amount_specified: u64,
        base_fee_rate: u32,
        zero_for_one: bool,
        block_timestamp: u64,
    ) -> Result<Self> {
        let mut state = Self {
            amount_specified_remaining: amount_specified,
            amount_calculated: 0,
            sqrt_price_x64: pool_state.sqrt_price_x64,
            tick: pool_state.tick_current,
            fee_growth_global_x64: if pool_state.is_fee_on_token0(zero_for_one) {
                pool_state.fee_growth_global_0_x64
            } else {
                pool_state.fee_growth_global_1_x64
            },
            lp_fee: 0,
            protocol_fee: 0,
            fund_fee: 0,
            liquidity: pool_state.liquidity,
            sqrt_price_next_x64: 0,
            tick_next: 0,
            base_fee_rate: base_fee_rate,
            tick_spacing: pool_state.tick_spacing,
            tick_spacing_index: 0,
            dynamic_fee_info: pool_state.get_dynamic_fee_info(),
        };
        if let Some(dynamic_fee_info) = &mut state.dynamic_fee_info {
            state.tick_spacing_index = tick_spacing_index_from_tick(state.tick, state.tick_spacing);
            dynamic_fee_info.update_reference(state.tick_spacing_index, block_timestamp)?;
        }
        Ok(state)
    }

    /// Apply swap step result by updating remaining and calculated amounts
    pub fn apply_swap_amounts(
        &mut self,
        amount_in: u64,
        amount_out: u64,
        fee_amount: u64,
        is_base_input: bool,
        is_fee_on_input: bool,
        protocol_fee_rate: u32,
        fund_fee_rate: u32,
    ) -> Result<()> {
        // Calculate the actual amount_in consumed by user
        // If fee is from input, user pays amount_in + fee_amount; otherwise just amount_in
        let amount_in_consumed = if is_fee_on_input {
            amount_in
                .checked_add(fee_amount)
                .ok_or(ErrorCode::CalculateOverflow)?
        } else {
            amount_in
        };

        if is_base_input {
            // Exact Input Swap: deduct consumed input from remaining, add output to calculated
            self.amount_specified_remaining = self
                .amount_specified_remaining
                .checked_sub(amount_in_consumed)
                .ok_or(ErrorCode::CalculateOverflow)?;
            // amount_out is already net output (fee already deducted if fee is from output)
            self.amount_calculated = self
                .amount_calculated
                .checked_add(amount_out)
                .ok_or(ErrorCode::CalculateOverflow)?;
        } else {
            // Exact Output Swap: deduct output from remaining, add consumed input to calculated
            self.amount_specified_remaining = self
                .amount_specified_remaining
                .checked_sub(amount_out)
                .ok_or(ErrorCode::CalculateOverflow)?;
            self.amount_calculated = self
                .amount_calculated
                .checked_add(amount_in_consumed)
                .ok_or(ErrorCode::CalculateOverflow)?;
        }
        self.spilt_fees(fee_amount, protocol_fee_rate, fund_fee_rate)?;
        Ok(())
    }

    pub fn spilt_fees(
        &mut self,
        fee_amont: u64,
        protocol_fee_rate: u32,
        fund_fee_rate: u32,
    ) -> Result<()> {
        let denom = FEE_RATE_DENOMINATOR_VALUE as u128;
        let fee_u128 = fee_amont as u128;

        let protocol_fee_delta = if protocol_fee_rate > 0 {
            (fee_u128 * protocol_fee_rate as u128 / denom) as u64
        } else {
            0
        };
        let fund_fee_delta = if fund_fee_rate > 0 {
            (fee_u128 * fund_fee_rate as u128 / denom) as u64
        } else {
            0
        };

        if protocol_fee_delta > 0 {
            self.protocol_fee = self
                .protocol_fee
                .checked_add(protocol_fee_delta)
                .ok_or(ErrorCode::CalculateOverflow)?;
        }
        if fund_fee_delta > 0 {
            self.fund_fee = self
                .fund_fee
                .checked_add(fund_fee_delta)
                .ok_or(ErrorCode::CalculateOverflow)?;
        }

        let remaining_fee = fee_amont
            .checked_sub(protocol_fee_delta)
            .and_then(|v| v.checked_sub(fund_fee_delta))
            .ok_or(ErrorCode::CalculateOverflow)?;

        if self.liquidity > 0 {
            let fee_growth_global_x64_delta = U128::from(remaining_fee)
                .mul_div_floor(U128::from(fixed_point_64::Q64), U128::from(self.liquidity))
                .ok_or(ErrorCode::CalculateOverflow)?
                .as_u128();

            self.fee_growth_global_x64 = self
                .fee_growth_global_x64
                .wrapping_add(fee_growth_global_x64_delta);
            self.lp_fee = self
                .lp_fee
                .checked_add(remaining_fee)
                .ok_or(ErrorCode::CalculateOverflow)?;
        } else {
            self.protocol_fee = self
                .protocol_fee
                .checked_add(remaining_fee)
                .ok_or(ErrorCode::CalculateOverflow)?;
        }
        Ok(())
    }

    /// Settle the per-token deltas and trade-fee split after the swap loop.
    /// Returns `(amount_0, amount_1, trade_fee_0, trade_fee_1)`:
    /// - `amount_*` are the net token_0 / token_1 deltas the pool absorbs or releases.
    /// - `trade_fee_*` is the total AMM trade fee (lp + protocol + fund) charged on the
    ///   fee-side token (the other is zero).
    pub fn settle_amounts(
        &self,
        amount_specified: u64,
        zero_for_one: bool,
        is_base_input: bool,
        fee_on_token0: bool,
    ) -> Result<(u64, u64, u64, u64)> {
        let consumed = amount_specified
            .checked_sub(self.amount_specified_remaining)
            .ok_or(ErrorCode::CalculateOverflow)?;
        let (amount_0, amount_1) = if zero_for_one == is_base_input {
            (consumed, self.amount_calculated)
        } else {
            (self.amount_calculated, consumed)
        };

        let total_trade_fee = self
            .lp_fee
            .checked_add(self.protocol_fee)
            .and_then(|v| v.checked_add(self.fund_fee))
            .ok_or(ErrorCode::CalculateOverflow)?;
        let (trade_fee_0, trade_fee_1) = if fee_on_token0 {
            (total_trade_fee, 0u64)
        } else {
            (0u64, total_trade_fee)
        };

        Ok((amount_0, amount_1, trade_fee_0, trade_fee_1))
    }

    fn get_target_price_based_on_next_tick(
        &mut self,
        tick_next: i32,
        zero_for_one: bool,
        sqrt_price_limit_x64: u128,
    ) -> Result<u128> {
        // Clamp tick_next to valid range
        self.tick_next = tick_next;
        if self.tick_next < tick_math::MIN_TICK {
            self.tick_next = tick_math::MIN_TICK;
        } else if self.tick_next > tick_math::MAX_TICK {
            self.tick_next = tick_math::MAX_TICK;
        }

        // Calculate sqrt_price for the next tick
        self.sqrt_price_next_x64 = tick_math::get_sqrt_price_at_tick(self.tick_next)?;

        // Determine target price: either the next tick price or the limit price
        let target_price = if (zero_for_one && self.sqrt_price_next_x64 < sqrt_price_limit_x64)
            || (!zero_for_one && self.sqrt_price_next_x64 > sqrt_price_limit_x64)
        {
            sqrt_price_limit_x64
        } else {
            self.sqrt_price_next_x64
        };

        // Validate swap direction
        if zero_for_one {
            require_gte!(self.tick, self.tick_next);
            require_gte!(self.sqrt_price_x64, self.sqrt_price_next_x64);
            require_gte!(self.sqrt_price_x64, target_price);
        } else {
            require_gt!(self.tick_next, self.tick);
            require_gte!(self.sqrt_price_next_x64, self.sqrt_price_x64);
            require_gte!(target_price, self.sqrt_price_x64);
        }

        Ok(target_price)
    }

    pub fn update_volatility_accumulator(&mut self) -> Result<()> {
        if let Some(dynamic_fee_info) = &mut self.dynamic_fee_info {
            dynamic_fee_info.update_volatility_accumulator(self.tick_spacing_index)?;
        }
        Ok(())
    }

    pub fn update_dynamic_fee_index(
        &mut self,
        zero_for_one: bool,
        is_skipped_tick_spacing: bool,
    ) -> Result<()> {
        if let Some(dynamic_fee_info) = &self.dynamic_fee_info {
            if is_skipped_tick_spacing {
                let tick_index = if self.sqrt_price_x64 == self.sqrt_price_next_x64 {
                    self.tick_next
                } else {
                    self.tick
                };
                let mut tick_spacing_index =
                    tick_spacing_index_from_tick(tick_index, self.tick_spacing);
                if !zero_for_one && tick_index % (self.tick_spacing as i32) == 0 {
                    tick_spacing_index = tick_spacing_index - 1;
                }
                self.tick_spacing_index = tick_spacing_index;

                if dynamic_fee_info.volatility_accumulator
                    != dynamic_fee_info.max_volatility_accumulator
                {
                    self.update_volatility_accumulator()?;
                }
            }
            self.tick_spacing_index += if zero_for_one { -1 } else { 1 };
        }
        Ok(())
    }

    pub fn get_spacing_bounded_price(
        &self,
        target_price: u128,
        zero_for_one: bool,
    ) -> Result<(bool, u128, Option<i32>)> {
        if let Some(dynamic_fee_info) = &self.dynamic_fee_info {
            if self.liquidity == 0
                || dynamic_fee_info.volatility_accumulator
                    == dynamic_fee_info.max_volatility_accumulator
            {
                return Ok((true, target_price, None));
            }

            let tick_spacing_i32 = i32::from(self.tick_spacing);
            let bounded_tick = if zero_for_one {
                self.tick_spacing_index.saturating_mul(tick_spacing_i32)
            } else {
                self.tick_spacing_index
                    .saturating_add(1)
                    .saturating_mul(tick_spacing_i32)
            };
            let bounded_tick_clamped = bounded_tick.clamp(tick_math::MIN_TICK, tick_math::MAX_TICK);
            let bounded_sqrt_price = tick_math::get_sqrt_price_at_tick(bounded_tick_clamped)?;

            if zero_for_one {
                if target_price > bounded_sqrt_price {
                    Ok((false, target_price, None))
                } else {
                    Ok((false, bounded_sqrt_price, Some(bounded_tick_clamped)))
                }
            } else {
                if target_price < bounded_sqrt_price {
                    Ok((false, target_price, None))
                } else {
                    Ok((false, bounded_sqrt_price, Some(bounded_tick_clamped)))
                }
            }
        } else {
            Ok((true, target_price, None))
        }
    }

    pub fn get_total_fee_rate(&self) -> Result<u32> {
        // Use base + dynamic fee if dynamic fee is enabled
        if let Some(dynamic_fee_info) = &self.dynamic_fee_info {
            let dynamic_fee_rate =
                Self::compute_dynamic_fee_rate(dynamic_fee_info, self.tick_spacing)?;
            let total_fee_rate = self.base_fee_rate + dynamic_fee_rate;
            return Ok(total_fee_rate.min(MAX_FEE_RATE_NUMERATOR));
        }
        // Use base fee if not in launch phase and dynamic fee is disabled
        Ok(self.base_fee_rate)
    }

    /// Computes the dynamic fee rate based on volatility accumulator.
    ///
    /// The dynamic fee rate is calculated using a quadratic formula that maps the squared
    /// volatility accumulator to a fee rate. This creates a non-linear relationship where
    /// higher volatility results in exponentially higher fees, providing stronger protection
    /// against market manipulation during volatile periods.
    fn compute_dynamic_fee_rate(
        dynamic_fee_info: &DynamicFeeInfo,
        tick_spacing: u16,
    ) -> Result<u32> {
        let crossed = dynamic_fee_info.volatility_accumulator * tick_spacing as u32;

        // Square the crossed value to create quadratic fee scaling
        let squared = u64::from(crossed) * u64::from(crossed);

        let denominator = U128::from(DYNAMIC_FEE_CONTROL_DENOMINATOR)
            * U128::from(VOLATILITY_ACCUMULATOR_SCALE)
            * U128::from(VOLATILITY_ACCUMULATOR_SCALE);

        // Compute fee rate using ceiling division to ensure minimum fee protection
        let fee_rate = U128::from(dynamic_fee_info.dynamic_fee_control)
            .mul_div_ceil(U128::from(squared), denominator)
            .ok_or(ErrorCode::CalculateOverflow)?
            .as_u128();
        // bound the fee rate to the maximum fee rate
        if fee_rate > MAX_FEE_RATE_NUMERATOR as u128 {
            Ok(MAX_FEE_RATE_NUMERATOR)
        } else {
            Ok(fee_rate as u32)
        }
    }
}

/// Aggregated outcome returned by `swap_internal` after the swap loop finishes.
#[allow(dead_code)]
#[derive(Debug, Clone, Copy)]
pub struct SwapInternalResult {
    /// Net token_0 amount the pool absorbs (input side) or releases (output side)
    pub amount_0: u64,
    /// Net token_1 amount the pool absorbs (input side) or releases (output side)
    pub amount_1: u64,
    /// Total AMM trade fee (lp + protocol + fund) charged in token_0 during the swap
    pub trade_fee_0: u64,
    /// Total AMM trade fee (lp + protocol + fund) charged in token_1 during the swap
    pub trade_fee_1: u64,
    /// Pool sqrt(price) (Q64.64) after the swap
    pub sqrt_price_x64: u128,
    /// Pool liquidity after the swap
    pub liquidity: u128,
    /// Pool current tick after the swap
    pub tick: i32,
}

/// Upstream `swap_internal` (L501-831) on in-memory state. `pool_state`,
/// `tick_arrays` and `tickarray_bitmap_extension` are mutated exactly as the
/// program mutates its accounts (limit-order fills, tick crossings, bitmap flips),
/// so callers must pass scratch copies.
#[allow(clippy::too_many_arguments)]
pub fn swap_internal(
    pool_id: &solana_sdk::pubkey::Pubkey,
    amm_config: &AmmConfig,
    pool_state: &mut PoolState,
    tick_arrays: &mut HashMap<i32, TickArrayState>,
    tickarray_bitmap_extension: &mut Option<TickArrayBitmapExtension>,
    amount_specified: u64,
    sqrt_price_limit_x64: u128,
    zero_for_one: bool,
    is_base_input: bool,
    block_timestamp: u32,
) -> Result<SwapInternalResult> {
    require!(amount_specified != 0, ErrorCode::ZeroAmountSpecified);
    if !pool_state.get_status_by_bit(PoolStatusBitIndex::Swap) {
        return err!(ErrorCode::NotApproved);
    }
    require!(
        if zero_for_one {
            sqrt_price_limit_x64 < pool_state.sqrt_price_x64
                && sqrt_price_limit_x64 > tick_math::MIN_SQRT_PRICE_X64
        } else {
            sqrt_price_limit_x64 > pool_state.sqrt_price_x64
                && sqrt_price_limit_x64 < tick_math::MAX_SQRT_PRICE_X64
        },
        ErrorCode::SqrtPriceLimitOverflow
    );

    // Upstream: `pool_state.update_reward_infos(block_timestamp)` — reward growth
    // accumulators only feed `TickState::cross`'s reward bookkeeping, never amounts.
    let updated_reward_infos = pool_state.reward_infos;

    let (mut first_tick_array_contains_pool_tick, first_valid_tick_array_start_index) =
        pool_state.get_first_initialized_tick_array(tickarray_bitmap_extension, zero_for_one)?;
    let mut current_valid_tick_array_start_index = first_valid_tick_array_start_index;

    // Upstream pops caller-supplied arrays until the start index matches; a missing
    // array is `NotEnoughTickArrayAccount`.
    let mut tick_array_current = *tick_arrays
        .get(&current_valid_tick_array_start_index)
        .ok_or(ErrorCode::NotEnoughTickArrayAccount)?;
    require_keys_eq!(tick_array_current.pool_id, *pool_id);
    require_eq!(
        tick_array_current.start_tick_index,
        current_valid_tick_array_start_index,
        ErrorCode::InvalidFirstTickArrayAccount
    );

    // Determine if fee should be collected from input token (only need to calculate once)
    let is_fee_on_input = pool_state.is_fee_on_input(zero_for_one);
    let mut state = SwapState::new(
        pool_state,
        amount_specified,
        amm_config.trade_fee_rate,
        zero_for_one,
        block_timestamp as u64,
    )?;
    // Main swap loop: continue swapping until we've consumed all input/output or reached the price limit
    // Each iteration processes one step from current price to the next initialized tick
    while state.amount_specified_remaining != 0 && state.sqrt_price_x64 != sqrt_price_limit_x64 {
        let mut next_initialized_tick = {
            // First, try to find next initialized tick in current tick array
            if let Some(tick_state) = tick_array_current.next_initialized_tick(
                state.tick,
                pool_state.tick_spacing,
                zero_for_one,
            )? {
                *tick_state
            }
            // If not found and the first tick array doesn't contain pool's current tick,
            // use the first initialized tick in current array (only happens once in the first iteration)
            else if !first_tick_array_contains_pool_tick {
                first_tick_array_contains_pool_tick = true;
                *tick_array_current.first_initialized_tick(zero_for_one)?
            }
            // Otherwise, need to move to next tick array
            else {
                let next_tick_array_index = pool_state
                    .next_initialized_tick_array_start_index(
                        tickarray_bitmap_extension,
                        current_valid_tick_array_start_index,
                        zero_for_one,
                    )?
                    .ok_or(ErrorCode::LiquidityInsufficient)?;

                // Advance to the next tick array (keep the finished one's mutations).
                tick_arrays.insert(tick_array_current.start_tick_index, tick_array_current);
                tick_array_current = *tick_arrays
                    .get(&next_tick_array_index)
                    .ok_or(ErrorCode::NotEnoughTickArrayAccount)?;
                require_keys_eq!(tick_array_current.pool_id, *pool_id);
                current_valid_tick_array_start_index = next_tick_array_index;

                *tick_array_current.first_initialized_tick(zero_for_one)?
            }
        };
        require_eq!(next_initialized_tick.is_initialized(), true);

        let target_price = state.get_target_price_based_on_next_tick(
            next_initialized_tick.tick,
            zero_for_one,
            sqrt_price_limit_x64,
        )?;

        let mut liquidity_next = state.liquidity;
        loop {
            state.update_volatility_accumulator()?;
            let total_fee_rate = state.get_total_fee_rate()?;
            let (is_skipped_tick_spacing, bounded_price, bounded_tick_opt) =
                state.get_spacing_bounded_price(target_price, zero_for_one)?;

            let is_price_change = state.sqrt_price_x64 != bounded_price;
            let swap_computed_result = if is_price_change {
                let swap_computed_result = swap_math::compute_swap(
                    state.sqrt_price_x64,
                    bounded_price,
                    state.liquidity,
                    state.amount_specified_remaining,
                    total_fee_rate,
                    is_base_input,
                    zero_for_one,
                    is_fee_on_input,
                )?;
                state.apply_swap_amounts(
                    swap_computed_result.amount_in,
                    swap_computed_result.amount_out,
                    swap_computed_result.fee_amount,
                    is_base_input,
                    is_fee_on_input,
                    amm_config.protocol_fee_rate,
                    amm_config.fund_fee_rate,
                )?;
                swap_computed_result
            } else {
                swap_math::SwapComputationResult::new(bounded_price)
            };
            let limit_order_unfilled_amount_before =
                next_initialized_tick.limit_order_unfilled_amount()?;
            if state.sqrt_price_next_x64 == swap_computed_result.sqrt_price_next_x64 {
                // Match limit orders on this boundary tick at the pre-advance `total_fee_rate`.
                let limit_order_result = next_initialized_tick.match_limit_order_with_sqrt_price(
                    state.amount_specified_remaining,
                    zero_for_one,
                    is_base_input,
                    total_fee_rate,
                    is_fee_on_input,
                    state.sqrt_price_next_x64,
                )?;
                if limit_order_result.amount_in != 0
                    || limit_order_result.amount_out != 0
                    || limit_order_result.amm_fee_amount != 0
                {
                    state.apply_swap_amounts(
                        limit_order_result.amount_in,
                        limit_order_result.amount_out,
                        limit_order_result.amm_fee_amount,
                        is_base_input,
                        is_fee_on_input,
                        amm_config.protocol_fee_rate,
                        amm_config.fund_fee_rate,
                    )?;
                }
                if !next_initialized_tick.is_initialized() {
                    tick_array_current.update_initialized_tick_count(false)?;
                    if tick_array_current.initialized_tick_count == 0 {
                        pool_state.flip_tick_array_bit(
                            tickarray_bitmap_extension.as_mut(),
                            tick_array_current.start_tick_index,
                        )?;
                    }
                }

                if next_initialized_tick.has_liquidity()
                    && !next_initialized_tick.has_limit_orders()
                {
                    // Use current fee growth for each token: the one that receives fees this swap
                    // is updated in state, the other stays at pool value.
                    let fee_on_token0 = pool_state.is_fee_on_token0(zero_for_one);
                    let mut liquidity_net = next_initialized_tick.cross(
                        if fee_on_token0 {
                            state.fee_growth_global_x64
                        } else {
                            pool_state.fee_growth_global_0_x64
                        },
                        if fee_on_token0 {
                            pool_state.fee_growth_global_1_x64
                        } else {
                            state.fee_growth_global_x64
                        },
                        &updated_reward_infos,
                    );
                    if zero_for_one {
                        liquidity_net = liquidity_net.neg();
                    }
                    liquidity_next = liquidity_math::add_delta(state.liquidity, liquidity_net)?;
                }

                tick_array_current.update_tick_state(
                    next_initialized_tick.tick,
                    pool_state.tick_spacing.into(),
                    next_initialized_tick,
                )?;

                // Update tick based on limit order status and swap direction
                state.tick = if (zero_for_one && !next_initialized_tick.has_limit_orders())
                    || (!zero_for_one && next_initialized_tick.has_limit_orders())
                {
                    state.tick_next - 1
                } else {
                    state.tick_next
                };
            } else if state.sqrt_price_x64 != swap_computed_result.sqrt_price_next_x64 {
                // recompute unless we're on a lower tick boundary (i.e. already transitioned ticks), and haven't moved
                state.tick = match bounded_tick_opt {
                    Some(t) if swap_computed_result.sqrt_price_next_x64 == bounded_price => t,
                    _ => {
                        tick_math::get_tick_at_sqrt_price(swap_computed_result.sqrt_price_next_x64)?
                    }
                };
            }
            state.sqrt_price_x64 = swap_computed_result.sqrt_price_next_x64;
            state.update_dynamic_fee_index(zero_for_one, is_skipped_tick_spacing)?;
            if state.amount_specified_remaining == 0 || state.sqrt_price_x64 == target_price {
                let limit_order_unfilled_amount_after =
                    next_initialized_tick.limit_order_unfilled_amount()?;
                // One of the two parties must be equal to 0 to exit the loop
                if state.amount_specified_remaining != 0
                    && limit_order_unfilled_amount_after != limit_order_unfilled_amount_before
                {
                    require_eq!(limit_order_unfilled_amount_after, 0);
                }
                break;
            }
        }
        state.liquidity = liquidity_next;
    }
    tick_arrays.insert(tick_array_current.start_tick_index, tick_array_current);

    let (amount_0, amount_1, trade_fee_0, trade_fee_1) = state.settle_amounts(
        amount_specified,
        zero_for_one,
        is_base_input,
        pool_state.is_fee_on_token0(zero_for_one),
    )?;

    Ok(SwapInternalResult {
        amount_0,
        amount_1,
        trade_fee_0,
        trade_fee_1,
        sqrt_price_x64: state.sqrt_price_x64,
        liquidity: state.liquidity,
        tick: state.tick,
    })
}

/// The checks `exact_internal` / `exact_internal_v2` wrap around `swap_internal` for an
/// exact-input swap with `sqrt_price_limit_x64 = 0` (what routers send), returning the
/// amount the pool transfers to the user. Transfer-fee mints are out of scope (the
/// caller refuses Token-2022 mints with extensions), so `amount_calculate_specified`
/// equals `amount_in` and the transferred output equals the swap output.
#[allow(clippy::too_many_arguments)]
pub fn exact_input(
    pool_id: &solana_sdk::pubkey::Pubkey,
    amm_config: &AmmConfig,
    pool_state: &mut PoolState,
    tick_arrays: &mut HashMap<i32, TickArrayState>,
    tickarray_bitmap_extension: &mut Option<TickArrayBitmapExtension>,
    amount_in: u64,
    zero_for_one: bool,
    block_timestamp: u64,
) -> Result<u64> {
    require_gt!(block_timestamp, pool_state.open_time);
    let swap_price_before = pool_state.sqrt_price_x64;
    let swap_result = swap_internal(
        pool_id,
        amm_config,
        pool_state,
        tick_arrays,
        tickarray_bitmap_extension,
        amount_in,
        if zero_for_one {
            tick_math::MIN_SQRT_PRICE_X64 + 1
        } else {
            tick_math::MAX_SQRT_PRICE_X64 - 1
        },
        zero_for_one,
        true,
        // `oracle::block_timestamp()`: Clock::unix_timestamp truncated to u32.
        block_timestamp as u32,
    )?;
    require!(
        swap_result.amount_0 != 0 && swap_result.amount_1 != 0,
        ErrorCode::TooSmallInputOrOutputAmount
    );
    if zero_for_one {
        require_gte!(swap_price_before, swap_result.sqrt_price_x64);
    } else {
        require_gte!(swap_result.sqrt_price_x64, swap_price_before);
    }
    // Doesn't allow partial fills without a specified limit price.
    let (consumed, output) = if zero_for_one {
        (swap_result.amount_0, swap_result.amount_1)
    } else {
        (swap_result.amount_1, swap_result.amount_0)
    };
    require_eq!(amount_in, consumed);
    Ok(output)
}
