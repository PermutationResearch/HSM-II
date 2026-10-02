//! Tests for the vendored Raydium CLMM quoter.
//!
//! * Ported upstream tests (raydium-clmm @ ed1eb415) that pin rounding and loop
//!   semantics: tick math round-trips, the exact-input partial-step fee invariants,
//!   the fee-on-output dust fixes, a limit-order partial/full fill + cross, and the
//!   dynamic-fee rate formula.
//! * Bitmap navigation with asserted start indexes.
//! * Decoder offsets and one end-to-end quote on a mainnet snapshot of the JUP/USDC
//!   pool `Fu5uXjR17rGbUur294Ke3UxCH8JF5nWYYCe9wqNjDuFr` (pool, AmmConfig, bitmap
//!   extension, tick array -14400 and Clock, all read at slot 451920728; the pool
//!   and tick array bytes were re-read unchanged at slot 451920766, after Jupiter
//!   quoted at context slot 451920763).

use super::error::ErrorCode;
use super::libraries::{fixed_point_64, liquidity_math, swap_math, tick_math, MulDiv, U1024};
use super::states::*;
use super::swap::{swap_internal, SwapInternalResult, SwapState};
use super::*;
use base64::Engine;
use std::ops::Neg;
use std::str::FromStr;

// ---------------------------------------------------------------- builders

fn build_pool(
    tick_current: i32,
    tick_spacing: u16,
    sqrt_price_x64: u128,
    liquidity: u128,
) -> PoolState {
    PoolState {
        tick_current,
        tick_spacing,
        sqrt_price_x64,
        liquidity,
        token_mint_0: Pubkey::new_unique(),
        token_mint_1: Pubkey::new_unique(),
        amm_config: Pubkey::new_unique(),
        ..PoolState::default()
    }
}

fn build_tick(tick: i32, liquidity_gross: u128, liquidity_net: i128) -> TickState {
    TickState {
        tick,
        liquidity_gross,
        liquidity_net,
        ..TickState::default()
    }
}

struct TickArrayInfo {
    start_tick_index: i32,
    ticks: Vec<TickState>,
}

/// Upstream `build_swap_param`: trade fee 1000, arrays registered in the pool bitmap.
fn build_swap_param(
    pool_id: Pubkey,
    tick_current: i32,
    tick_spacing: u16,
    sqrt_price_x64: u128,
    liquidity: u128,
    tick_array_infos: Vec<TickArrayInfo>,
) -> (AmmConfig, PoolState, HashMap<i32, TickArrayState>) {
    let amm_config = AmmConfig {
        trade_fee_rate: 1000,
        tick_spacing,
        ..Default::default()
    };
    let mut pool = build_pool(tick_current, tick_spacing, sqrt_price_x64, liquidity);
    let mut arrays = HashMap::new();
    for info in tick_array_infos {
        let mut array = TickArrayState {
            pool_id,
            start_tick_index: info.start_tick_index,
            initialized_tick_count: info.ticks.len() as u8,
            ..TickArrayState::default()
        };
        for tick in info.ticks {
            *array.get_tick_state_mut(tick.tick, tick_spacing).unwrap() = tick;
        }
        arrays.insert(info.start_tick_index, array);
        pool.flip_tick_array_bit(None, info.start_tick_index)
            .unwrap();
    }
    (amm_config, pool, arrays)
}

#[allow(clippy::too_many_arguments)]
fn run_swap(
    pool_id: &Pubkey,
    amm_config: &AmmConfig,
    pool: &mut PoolState,
    arrays: &mut HashMap<i32, TickArrayState>,
    amount: u64,
    sqrt_price_limit_x64: u128,
    zero_for_one: bool,
    is_base_input: bool,
) -> std::result::Result<SwapInternalResult, ErrorCode> {
    let result = swap_internal(
        pool_id,
        amm_config,
        pool,
        arrays,
        &mut None,
        amount,
        sqrt_price_limit_x64,
        zero_for_one,
        is_base_input,
        1_790_000_000,
    )?;
    // Upstream's `update_after_swap` write-back (price, tick, liquidity) so
    // consecutive swaps see the moved pool.
    pool.tick_current = result.tick;
    pool.sqrt_price_x64 = result.sqrt_price_x64;
    pool.liquidity = result.liquidity;
    Ok(result)
}

fn tick_state(arrays: &HashMap<i32, TickArrayState>, tick_index: i32) -> TickState {
    arrays
        .values()
        .flat_map(|array| array.ticks.iter())
        .find(|tick| tick.tick == tick_index)
        .copied()
        .expect("tick present")
}

// ---------------------------------------------------------------- tick math (ported)

#[test]
fn tick_math_min_max_match_the_constants() {
    assert_eq!(
        tick_math::get_sqrt_price_at_tick(tick_math::MIN_TICK).unwrap(),
        tick_math::MIN_SQRT_PRICE_X64
    );
    assert_eq!(
        tick_math::get_sqrt_price_at_tick(tick_math::MAX_TICK).unwrap(),
        tick_math::MAX_SQRT_PRICE_X64
    );
    assert_eq!(
        tick_math::get_tick_at_sqrt_price(tick_math::MIN_SQRT_PRICE_X64).unwrap(),
        tick_math::MIN_TICK
    );
    assert_eq!(
        tick_math::get_tick_at_sqrt_price(tick_math::MAX_SQRT_PRICE_X64 - 1).unwrap(),
        tick_math::MAX_TICK - 1
    );
}

#[test]
fn tick_math_rounds_down_on_both_sides_of_zero() {
    for tick in [-28861, 28861] {
        let sqrt = tick_math::get_sqrt_price_at_tick(tick).unwrap();
        assert_eq!(tick_math::get_tick_at_sqrt_price(sqrt).unwrap(), tick);
        assert_eq!(tick_math::get_tick_at_sqrt_price(sqrt + 1).unwrap(), tick);
        assert_eq!(
            tick_math::get_tick_at_sqrt_price(sqrt - 1).unwrap(),
            tick - 1
        );
        let next = tick_math::get_sqrt_price_at_tick(tick + 1).unwrap();
        assert_eq!(tick_math::get_tick_at_sqrt_price(next - 1).unwrap(), tick);
    }
}

#[test]
fn tick_math_round_trips_on_a_stride() {
    for tick in (tick_math::MIN_TICK..tick_math::MAX_TICK).step_by(997) {
        let sqrt = tick_math::get_sqrt_price_at_tick(tick).unwrap();
        assert_eq!(
            tick_math::get_tick_at_sqrt_price(sqrt).unwrap(),
            tick,
            "tick {tick}"
        );
    }
}

// ---------------------------------------------------------------- compute_swap (ported)

/// Upstream `swap_math::partial_step_exact_input_fee_invariants`.
#[test]
fn partial_step_exact_input_fee_invariants() {
    const FEE_RATE: u32 = 2_500;
    let scenarios: &[(i32, i32, u128)] = &[
        (1_000, tick_math::MIN_TICK, 1u128 << 40),
        (1_000, tick_math::MIN_TICK, 1u128 << 60),
        (-1_000, tick_math::MAX_TICK, 1u128 << 40),
        (-1_000, tick_math::MAX_TICK, 1u128 << 60),
        (0, -100_000, 1_000_000_000_000),
        (0, 100_000, 1_000_000_000_000),
    ];
    for &(tc, tt, liquidity) in scenarios {
        let sqrt_current = tick_math::get_sqrt_price_at_tick(tc).unwrap();
        let sqrt_target = tick_math::get_sqrt_price_at_tick(tt).unwrap();
        let zero_for_one = sqrt_current > sqrt_target;
        for amount in [1_000_000u64, 1_000_000_000, 1_000_000_000_000] {
            // fee on input: amount_in + fee == gross input.
            let r = swap_math::compute_swap(
                sqrt_current,
                sqrt_target,
                liquidity,
                amount,
                FEE_RATE,
                true,
                zero_for_one,
                true,
            )
            .unwrap();
            assert_ne!(r.sqrt_price_next_x64, sqrt_target);
            assert_eq!(r.amount_in + r.fee_amount, amount);
            assert!(r.amount_out > 0);

            // fee on output: full input charged, fee = ceil(gross_out * rate / 1e6).
            let r = swap_math::compute_swap(
                sqrt_current,
                sqrt_target,
                liquidity,
                amount,
                FEE_RATE,
                true,
                zero_for_one,
                false,
            )
            .unwrap();
            assert_eq!(r.amount_in, amount);
            let gross = r.amount_out + r.fee_amount;
            assert_eq!(
                r.fee_amount,
                gross
                    .mul_div_ceil(FEE_RATE.into(), FEE_RATE_DENOMINATOR_VALUE.into())
                    .unwrap()
            );
        }
    }
}

#[test]
fn compute_swap_reaching_the_target_charges_fee_grossed_up_from_amount_in() {
    // Full step: fee = ceil(amount_in * rate / (1e6 - rate)), not amount_remaining - amount_in.
    let current = tick_math::get_sqrt_price_at_tick(0).unwrap();
    let target = tick_math::get_sqrt_price_at_tick(-1).unwrap();
    let r = swap_math::compute_swap(
        current,
        target,
        1_000_000_000_000,
        u64::MAX / 4,
        2_500,
        true,
        true,
        true,
    )
    .unwrap();
    assert_eq!(r.sqrt_price_next_x64, target);
    assert_eq!(
        r.fee_amount,
        r.amount_in.mul_div_ceil(2_500, 1_000_000 - 2_500).unwrap()
    );
}

// ---------------------------------------------------------------- swap_internal (ported)

/// Upstream `exact_input_fee_from_output_dust_is_consumed_one_for_zero`.
#[test]
fn exact_input_fee_from_output_dust_is_consumed_one_for_zero() {
    let pool_id = Pubkey::new_unique();
    let liquidity = 100u128 * fixed_point_64::Q64;
    let (mut amm_config, mut pool, mut arrays) = build_swap_param(
        pool_id,
        0,
        1,
        tick_math::get_sqrt_price_at_tick(0).unwrap(),
        liquidity,
        vec![TickArrayInfo {
            start_tick_index: 0,
            ticks: vec![build_tick(59, 1, 0)],
        }],
    );
    amm_config.trade_fee_rate = 0;
    pool.fee_on = 1;
    assert!(!pool.is_fee_on_input(false));
    let result = run_swap(
        &pool_id,
        &amm_config,
        &mut pool,
        &mut arrays,
        150,
        tick_math::MAX_SQRT_PRICE_X64 - 1,
        false,
        true,
    )
    .unwrap();
    assert_eq!(result.amount_1, 150);
}

/// Upstream `exact_input_fee_from_output_dust_is_consumed_zero_for_one`.
#[test]
fn exact_input_fee_from_output_dust_is_consumed_zero_for_one() {
    let pool_id = Pubkey::new_unique();
    let liquidity = 100u128 * fixed_point_64::Q64;
    let (mut amm_config, mut pool, mut arrays) = build_swap_param(
        pool_id,
        59,
        1,
        tick_math::get_sqrt_price_at_tick(59).unwrap(),
        liquidity,
        vec![TickArrayInfo {
            start_tick_index: 0,
            ticks: vec![build_tick(0, 1, 0)],
        }],
    );
    amm_config.trade_fee_rate = 0;
    pool.fee_on = 2;
    assert!(!pool.is_fee_on_input(true));
    let result = run_swap(
        &pool_id,
        &amm_config,
        &mut pool,
        &mut arrays,
        150,
        tick_math::MIN_SQRT_PRICE_X64 + 1,
        true,
        true,
    )
    .unwrap();
    assert_eq!(result.amount_0, 150);
}

/// Upstream `test_zero_for_one_tick_assignment_with_limit_order`: reach the
/// limit-order tick without filling, fill 1,000 of it, then fill the rest and cross.
#[test]
fn limit_order_is_reached_then_partially_then_fully_filled_and_crossed() {
    let pool_id = Pubkey::new_unique();
    let liquidity = 5_124_165_121_219u128;
    let mut order_tick = build_tick(-10, 6_408_486_554, -6_408_486_554);
    order_tick.orders_amount = 1_000_000;
    let mut other_order_tick = build_tick(10, 0, 0);
    other_order_tick.orders_amount = 1_000_000;
    let (amm_config, mut pool, mut arrays) = build_swap_param(
        pool_id,
        0,
        1,
        tick_math::get_sqrt_price_at_tick(0).unwrap(),
        liquidity,
        vec![
            TickArrayInfo {
                start_tick_index: 0,
                ticks: vec![other_order_tick, build_tick(20, 790_917_615_645, 0)],
            },
            TickArrayInfo {
                start_tick_index: -60,
                ticks: vec![build_tick(-20, 1_330_680_689, -1_330_680_689), order_tick],
            },
        ],
    );
    let unfilled = tick_state(&arrays, -10)
        .limit_order_unfilled_amount()
        .unwrap();

    // 1) Reach tick -10 exactly: nothing fills.
    run_swap(
        &pool_id,
        &amm_config,
        &mut pool,
        &mut arrays,
        2_565_160_190,
        tick_math::get_sqrt_price_at_tick(-10).unwrap(),
        true,
        true,
    )
    .unwrap();
    assert_eq!(pool.tick_current, -10);
    assert_eq!(
        pool.sqrt_price_x64,
        tick_math::get_sqrt_price_at_tick(-10).unwrap()
    );
    assert_eq!(pool.liquidity, liquidity);
    let mut tick1 = tick_state(&arrays, -10);
    assert_eq!(tick1.limit_order_unfilled_amount().unwrap(), unfilled);

    // 2) Partial fill of exactly 1,000 output.
    let expected = tick1
        .match_limit_order(1000, true, false, amm_config.trade_fee_rate, true)
        .unwrap();
    let amount_in = expected.amount_in + expected.amm_fee_amount;
    let r = run_swap(
        &pool_id,
        &amm_config,
        &mut pool,
        &mut arrays,
        amount_in,
        tick_math::MIN_SQRT_PRICE_X64 + 1,
        true,
        true,
    )
    .unwrap();
    assert_eq!((r.amount_0, r.amount_1), (amount_in, 1000));
    assert_eq!(pool.tick_current, -10);
    assert_eq!(pool.liquidity, liquidity);
    let mut tick2 = tick_state(&arrays, -10);
    let unfilled2 = tick2.limit_order_unfilled_amount().unwrap();
    assert_eq!(unfilled - unfilled2, 1000);

    // 3) Fill the remainder and cross tick -10.
    let expected = tick2
        .match_limit_order(unfilled2, true, false, amm_config.trade_fee_rate, true)
        .unwrap();
    let amount_in = expected.amount_in + expected.amm_fee_amount;
    let r = run_swap(
        &pool_id,
        &amm_config,
        &mut pool,
        &mut arrays,
        amount_in,
        tick_math::get_sqrt_price_at_tick(-11).unwrap(),
        true,
        true,
    )
    .unwrap();
    assert_eq!((r.amount_0, r.amount_1), (amount_in, unfilled2));
    assert_eq!(pool.tick_current, -11);
    assert_eq!(
        pool.liquidity,
        liquidity_math::add_delta(liquidity, (-6_408_486_554i128).neg()).unwrap()
    );
    assert_eq!(
        tick_state(&arrays, -10)
            .limit_order_unfilled_amount()
            .unwrap(),
        0
    );
}

#[test]
fn swap_refuses_when_the_first_tick_array_is_not_loaded() {
    let pool_id = Pubkey::new_unique();
    let (amm_config, mut pool, mut arrays) = build_swap_param(
        pool_id,
        0,
        1,
        tick_math::get_sqrt_price_at_tick(0).unwrap(),
        1_000_000_000,
        vec![TickArrayInfo {
            start_tick_index: 0,
            ticks: vec![build_tick(30, 1, 0)],
        }],
    );
    arrays.clear();
    let err = run_swap(
        &pool_id,
        &amm_config,
        &mut pool,
        &mut arrays,
        1_000,
        tick_math::MAX_SQRT_PRICE_X64 - 1,
        false,
        true,
    )
    .unwrap_err();
    assert_eq!(err, ErrorCode::NotEnoughTickArrayAccount);
}

// ---------------------------------------------------------------- dynamic fee (ported)

/// Upstream `test_basic_dynamic_fee_calculation`, with the rate its comment derives:
/// crossed = 10_000 * 60; fee = ceil(1000 * crossed^2 / (1e5 * 1e4 * 1e4)) = 36.
#[test]
fn dynamic_fee_after_one_spacing_is_36_on_top_of_base() {
    let mut pool = build_pool(
        0,
        60,
        tick_math::get_sqrt_price_at_tick(0).unwrap(),
        1_000_000_000_000,
    );
    pool.dynamic_fee_info = DynamicFeeInfo {
        filter_period: 60,
        decay_period: 3600,
        reduction_factor: 5000,
        dynamic_fee_control: 1000,
        max_volatility_accumulator: 100_000,
        tick_spacing_index_reference: tick_spacing_index_from_tick(0, 60),
        last_update_timestamp: 1000,
        ..DynamicFeeInfo::default()
    };
    let mut state = SwapState::new(&pool, 1_000_000, 1000, true, 1000).unwrap();
    assert_eq!(state.get_total_fee_rate().unwrap(), 1000);
    state.tick_spacing_index = tick_spacing_index_from_tick(60, 60);
    state.update_volatility_accumulator().unwrap();
    assert_eq!(
        state.dynamic_fee_info.unwrap().volatility_accumulator,
        10_000
    );
    assert_eq!(state.get_total_fee_rate().unwrap(), 1036);
}

#[test]
fn dynamic_fee_reference_decays_after_filter_and_resets_after_decay_period() {
    let mut info = DynamicFeeInfo {
        filter_period: 60,
        decay_period: 600,
        reduction_factor: 5000,
        volatility_accumulator: 40_000,
        volatility_reference: 1,
        tick_spacing_index_reference: 3,
        last_update_timestamp: 1_000,
        ..DynamicFeeInfo::default()
    };
    let mut within_filter = info;
    within_filter.update_reference(7, 1_059).unwrap();
    assert_eq!(
        within_filter, info,
        "inside the filter period nothing moves"
    );
    let mut decayed = info;
    decayed.update_reference(7, 1_060).unwrap();
    assert_eq!(
        (
            decayed.tick_spacing_index_reference,
            decayed.volatility_reference,
            decayed.last_update_timestamp
        ),
        (7, 20_000, 1_060)
    );
    info.update_reference(7, 1_600).unwrap();
    assert_eq!(
        (info.volatility_reference, info.last_update_timestamp),
        (0, 1_600)
    );
}

#[test]
fn tick_spacing_index_floors_negative_ticks() {
    assert_eq!(tick_spacing_index_from_tick(-1, 10), -1);
    assert_eq!(tick_spacing_index_from_tick(-10, 10), -1);
    assert_eq!(tick_spacing_index_from_tick(-11, 10), -2);
    assert_eq!(tick_spacing_index_from_tick(9, 10), 0);
    assert_eq!(tick_spacing_index_from_tick(-120, 60), -2);
    assert_eq!(tick_spacing_index_from_tick(-121, 60), -3);
}

// ---------------------------------------------------------------- bitmap navigation

#[test]
fn default_bitmap_finds_neighbours_in_both_directions() {
    // spacing 10 → arrays of 600 ticks; bit = start/600 + 512.
    let mut words = [0u64; 16];
    for start in [-1_200i32, 0, 1_800] {
        let bit = (start / 600 + 512) as usize;
        words[bit / 64] |= 1 << (bit % 64);
    }
    let bitmap = U1024(words);
    let next = |from, zero_for_one| {
        super::libraries::next_initialized_tick_array_start_index(bitmap, from, 10, zero_for_one)
            .unwrap()
    };
    assert_eq!(next(0, false), (true, 1_800));
    assert_eq!(next(0, true), (true, -1_200));
    assert!(!next(-1_200, true).0, "nothing below -1200");
    assert!(!next(1_800, false).0, "nothing above 1800");
    assert_eq!(
        super::libraries::check_current_tick_array_is_initialized(bitmap, -1, 10).unwrap(),
        (false, -600),
        "tick -1 sits in array -600, which is not initialized"
    );
    assert_eq!(
        super::libraries::check_current_tick_array_is_initialized(bitmap, 1_799 + 600, 10).unwrap(),
        (true, 1_800)
    );
}

#[test]
fn extension_bitmap_covers_starts_beyond_the_default_range() {
    // spacing 1: default bitmap spans [-30720, 30720); extension bitmap 0 covers the next 30720.
    let mut extension = TickArrayBitmapExtension {
        pool_id: Pubkey::new_unique(),
        positive_tick_array_bitmap: [[0; 8]; EXTENSION_TICKARRAY_BITMAP_SIZE],
        negative_tick_array_bitmap: [[0; 8]; EXTENSION_TICKARRAY_BITMAP_SIZE],
    };
    extension.flip_tick_array_bit(30_720 + 60 * 5, 1).unwrap();
    extension.flip_tick_array_bit(-30_720 - 60 * 3, 1).unwrap();
    assert_eq!(
        extension
            .next_initialized_tick_array_from_one_bitmap(30_720 - 60, 1, false)
            .unwrap(),
        (true, 31_020)
    );
    assert_eq!(
        extension
            .next_initialized_tick_array_from_one_bitmap(-30_720, 1, true)
            .unwrap(),
        (true, -30_900)
    );
    // The pool walks default bitmap → extension when the default one is exhausted.
    let pool = build_pool(0, 1, tick_math::get_sqrt_price_at_tick(0).unwrap(), 1);
    let ext = Some(extension);
    assert_eq!(
        pool.next_initialized_tick_array_start_index(&ext, 0, false)
            .unwrap(),
        Some(31_020)
    );
    assert_eq!(
        pool.next_initialized_tick_array_start_index(&ext, 0, true)
            .unwrap(),
        Some(-30_900)
    );
    assert_eq!(
        pool.next_initialized_tick_array_start_index(&None, 0, true)
            .unwrap_err(),
        ErrorCode::MissingTickArrayBitmapExtensionAccount
    );
}

#[test]
fn tick_array_pda_uses_big_endian_start_index() {
    let pool = Pubkey::from_str("Fu5uXjR17rGbUur294Ke3UxCH8JF5nWYYCe9wqNjDuFr").unwrap();
    let expected = Pubkey::find_program_address(
        &[b"tick_array", pool.as_ref(), &(-14_400i32).to_be_bytes()],
        &PROGRAM_ID,
    )
    .0;
    assert_eq!(tick_array_address(&pool, -14_400), expected);
}

// ---------------------------------------------------------------- mainnet snapshot

fn fixture(name: &str) -> Vec<u8> {
    let b64 = match name {
        "pool" => include_str!("fixtures/pool.b64"),
        "amm_config" => include_str!("fixtures/amm_config.b64"),
        "bitmap_extension" => include_str!("fixtures/bitmap_extension.b64"),
        "tick_array" => include_str!("fixtures/tick_array.b64"),
        "clock" => include_str!("fixtures/clock.b64"),
        _ => unreachable!(),
    };
    base64::engine::general_purpose::STANDARD
        .decode(b64.trim())
        .unwrap()
}

const JUP_USDC_POOL: &str = "Fu5uXjR17rGbUur294Ke3UxCH8JF5nWYYCe9wqNjDuFr";

fn snapshot_state() -> RaydiumClmmPoolState {
    let address = Pubkey::from_str(JUP_USDC_POOL).unwrap();
    let pool = decode::decode_pool_state(&fixture("pool")).unwrap();
    let array = decode::decode_tick_array(&fixture("tick_array")).unwrap();
    let clock = fixture("clock");
    RaydiumClmmPoolState {
        address,
        pool,
        amm_config: decode::decode_amm_config(&fixture("amm_config")).unwrap(),
        bitmap_extension: Some(
            decode::decode_bitmap_extension(&fixture("bitmap_extension")).unwrap(),
        ),
        tick_arrays: HashMap::from([(array.start_tick_index, array)]),
        block_timestamp: i64::from_le_bytes(clock[32..40].try_into().unwrap()) as u64,
        pair_base_is_token_0: true,
        quotable: true,
        slot: 451_920_728,
    }
}

/// Expected values were read from the raw bytes with independently computed
/// offsets (Python, from the upstream struct field order).
#[test]
fn decoders_read_the_packed_layouts() {
    let pool = decode::decode_pool_state(&fixture("pool")).unwrap();
    assert_eq!(
        pool.amm_config,
        Pubkey::from_str("E64NGkDLLCdQ2yFNPcavaKptrEgmiQaNykUuLC1Qgwyp").unwrap()
    );
    assert_eq!(
        pool.token_mint_0,
        Pubkey::from_str("JUPyiwrYJFskUPiHa7hkeR8VUtAeFoSYbKedZNsDvCN").unwrap()
    );
    assert_eq!(
        pool.token_mint_1,
        Pubkey::from_str("EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v").unwrap()
    );
    assert_eq!((pool.mint_decimals_0, pool.mint_decimals_1), (6, 6));
    assert_eq!(pool.tick_spacing, 60);
    assert_eq!(pool.liquidity, 5_156_709_362);
    assert_eq!(pool.sqrt_price_x64, 10_571_080_139_311_501_441);
    assert_eq!(pool.tick_current, -11_136);
    assert_eq!(pool.fee_growth_global_0_x64, 9_606_430_481_661_951_800);
    assert_eq!(pool.fee_growth_global_1_x64, 3_546_000_044_110_433_478);
    assert_eq!(
        (pool.status, pool.fee_on, pool.open_time, pool.recent_epoch),
        (0, 0, 0, 1046)
    );
    assert_eq!(pool.tick_array_bitmap[7], 18_302_631_084_690_505_728);
    assert_eq!(pool.tick_array_bitmap[8], 1);
    assert_eq!(pool.get_dynamic_fee_info(), None);
    assert!(!pool.reward_infos[0].initialized());

    let config = decode::decode_amm_config(&fixture("amm_config")).unwrap();
    assert_eq!(
        (
            config.bump,
            config.index,
            config.protocol_fee_rate,
            config.trade_fee_rate
        ),
        (255, 1, 120_000, 2_500)
    );
    assert_eq!((config.tick_spacing, config.fund_fee_rate), (60, 40_000));

    let array = decode::decode_tick_array(&fixture("tick_array")).unwrap();
    assert_eq!(array.pool_id, Pubkey::from_str(JUP_USDC_POOL).unwrap());
    assert_eq!(array.start_tick_index, -14_400);
    assert_eq!(array.initialized_tick_count, 9);
    assert_eq!(array.ticks.iter().filter(|t| t.is_initialized()).count(), 9);
    let t1 = array.ticks[1];
    assert_eq!(
        (t1.tick, t1.liquidity_net, t1.liquidity_gross),
        (-14_340, 446_208_728, 446_208_728)
    );
    let t53 = array.ticks[53];
    assert_eq!(
        (t53.tick, t53.liquidity_net, t53.liquidity_gross),
        (-11_220, 18_776_289, 18_776_289)
    );

    let extension = decode::decode_bitmap_extension(&fixture("bitmap_extension")).unwrap();
    assert_eq!(extension.pool_id, Pubkey::from_str(JUP_USDC_POOL).unwrap());

    // Wrong account type is rejected by discriminator.
    assert!(decode::decode_pool_state(&fixture("tick_array")).is_err());
}

#[test]
fn snapshot_reachable_arrays_follow_the_bitmap() {
    let state = snapshot_state();
    let [down, up] = reachable_tick_arrays(&state.pool, &state.bitmap_extension, 3);
    assert_eq!(down[0], -14_400, "current array is initialized");
    assert_eq!(up[0], -14_400);
    assert_eq!(up[1], -10_800, "bit 509 (word 7) is the next array up");
}

/// Jupiter quoted 1,000 JUP → 290,166,759 USDC raw on this exact pool state
/// (context slot 451920763; pool + tick array bytes unchanged from 451920728 to 451920766).
#[test]
fn snapshot_quote_matches_jupiter_byte_for_byte() {
    let state = snapshot_state();
    assert_eq!(state.quote_exact_in(true, 1_000_000_000), Some(290_166_759));
}

/// Buying JUP moves the price up past the only loaded array; the swap needs array
/// -10800 (Jupiter: 100 USDC → 293,829,850 JUP), so the quote is refused, not guessed.
#[test]
fn snapshot_refuses_when_the_next_array_was_not_loaded() {
    let state = snapshot_state();
    assert_eq!(
        state.simulate_exact_input(false, 100_000_000),
        Err(ErrorCode::NotEnoughTickArrayAccount)
    );
    assert_eq!(state.quote_exact_in(false, 100_000_000), None);
}

#[test]
fn snapshot_refuses_disabled_pools_unopened_pools_and_token_2022_extensions() {
    let mut state = snapshot_state();
    state.pool.status = 1 << 4;
    assert_eq!(
        state.simulate_exact_input(true, 1_000_000),
        Err(ErrorCode::NotApproved)
    );
    let mut state = snapshot_state();
    state.pool.open_time = state.block_timestamp;
    assert_eq!(
        state.simulate_exact_input(true, 1_000_000),
        Err(ErrorCode::RequireGtViolated)
    );
    let mut state = snapshot_state();
    state.quotable = false;
    assert_eq!(state.quote_exact_in(true, 1_000_000), None);
}
