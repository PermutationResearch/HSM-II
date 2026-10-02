// Vendored from raydium-io/raydium-clmm programs/amm/src/libraries/big_num.rs @ ed1eb415.
// Upstream uses raydium's fork of parity `uint` 0.9.5 plus a hand-rolled
// `construct_bignum!` for U1024; crates.io `uint` 0.9.5 provides the same API
// (arithmetic, shifts, bit ops, leading/trailing_zeros, as_u64/as_u128, From<u128>),
// so all four widths are built with `construct_uint!`.
#![allow(clippy::all)]
#![allow(
    clippy::assign_op_pattern,
    clippy::ptr_offset_with_cast,
    clippy::manual_range_contains
)]

use uint::construct_uint;

construct_uint! {
    pub struct U128(2);
}

construct_uint! {
    pub struct U256(4);
}

construct_uint! {
    pub struct U512(8);
}

construct_uint! {
    pub struct U1024(16);
}
