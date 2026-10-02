// Vendored from raydium-io/raydium-clmm programs/amm/src/libraries/fixed_point_64.rs @ ed1eb415.
// Changes: Anchor imports -> local error shim; upstream #[cfg(test)] modules dropped.

/// A library for handling Q64.64 fixed point numbers
/// Used in sqrt_price_math.rs and liquidity_amounts.rs

pub const Q64: u128 = (u64::MAX as u128) + 1; // 2^64
pub const RESOLUTION: u8 = 64;
