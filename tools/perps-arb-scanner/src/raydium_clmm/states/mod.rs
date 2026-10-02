//! Account structs and state logic vendored from Raydium CLMM `programs/amm/src/states`
//! (HEAD ed1eb415). Anchor `zero_copy`/`#[account]` attributes are replaced by plain
//! `Clone + Copy` structs that `decode.rs` fills field-by-field in upstream
//! declaration order (so offsets follow the packed layout by construction), and
//! `AccountLoader`/`AccountInfo` parameters by in-memory values.
#![allow(dead_code, clippy::all)]

pub mod config;
pub mod decode;
pub mod pool;
pub mod pool_fee;
pub mod tick_array;
pub mod tickarray_bitmap_extension;

pub use config::*;
pub use pool::*;
pub use pool_fee::*;
pub use tick_array::*;
pub use tickarray_bitmap_extension::*;
