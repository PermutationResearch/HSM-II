//! Stand-in for the Anchor glue the vendored Raydium CLMM code relies on.
//!
//! Upstream uses `anchor_lang::prelude::{Result, require!, require_gt!, ...}` and
//! `#[error_code] enum ErrorCode`. Off-chain we only need "did the program fail,
//! and with which code", so every macro returns `Err(ErrorCode)` exactly where the
//! program would abort the transaction. The variant list is copied from
//! `programs/amm/src/error.rs` (HEAD ed1eb415) plus the generic Anchor
//! `require_*` violations.

// Variants mirror upstream even where this port never raises them.
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorCode {
    NotApproved,
    InvalidUpdateConfigFlag,
    AccountLack,
    ClosePositionErr,
    InvalidTickIndex,
    TickInvalidOrder,
    TickLowerOverflow,
    TickUpperOverflow,
    TickAndSpacingNotMatch,
    InvalidTickArray,
    InvalidTickArrayBoundary,
    SqrtPriceLimitOverflow,
    SqrtPriceX64,
    LiquiditySubValueErr,
    LiquidityAddValueErr,
    ForbidBothZeroForSupplyLiquidity,
    LiquidityInsufficient,
    PriceSlippageCheck,
    TooLittleOutputReceived,
    TooMuchInputPaid,
    ZeroAmountSpecified,
    InvalidInputPoolVault,
    TooSmallInputOrOutputAmount,
    NotEnoughTickArrayAccount,
    InvalidFirstTickArrayAccount,
    NotSupportMint,
    MissingTickArrayBitmapExtensionAccount,
    InsufficientLiquidityForDirection,
    MaxTokenOverflow,
    CalculateOverflow,
    InvalidLimitOrderAmount,
    InvalidDynamicFeeConfigParams,
    InvalidFeeOn,
    ZeroSqrtPrice,
    ZeroLiquidity,
    InvalidTickArrayBitmapExtensionAccount,
    // Anchor's generic `require_*!` failures.
    RequireViolated,
    RequireEqViolated,
    RequireGtViolated,
    RequireGteViolated,
    RequireKeysEqViolated,
}

impl std::fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(self, f)
    }
}

impl std::error::Error for ErrorCode {}

pub type Result<T> = std::result::Result<T, ErrorCode>;

macro_rules! require {
    ($cond:expr, $err:expr $(,)?) => {
        if !($cond) {
            return Err($err.into());
        }
    };
}

macro_rules! require_eq {
    ($a:expr, $b:expr $(,)?) => {
        if $a != $b {
            return Err($crate::raydium_clmm::error::ErrorCode::RequireEqViolated);
        }
    };
    ($a:expr, $b:expr, $err:expr $(,)?) => {
        if $a != $b {
            return Err($err.into());
        }
    };
}

macro_rules! require_keys_eq {
    ($a:expr, $b:expr $(,)?) => {
        if $a != $b {
            return Err($crate::raydium_clmm::error::ErrorCode::RequireKeysEqViolated);
        }
    };
}

macro_rules! require_gt {
    ($a:expr, $b:expr $(,)?) => {
        if !($a > $b) {
            return Err($crate::raydium_clmm::error::ErrorCode::RequireGtViolated);
        }
    };
    ($a:expr, $b:expr, $err:expr $(,)?) => {
        if !($a > $b) {
            return Err($err.into());
        }
    };
}

macro_rules! require_gte {
    ($a:expr, $b:expr $(,)?) => {
        if !($a >= $b) {
            return Err($crate::raydium_clmm::error::ErrorCode::RequireGteViolated);
        }
    };
    ($a:expr, $b:expr, $err:expr $(,)?) => {
        if !($a >= $b) {
            return Err($err.into());
        }
    };
}

macro_rules! err {
    ($err:expr) => {
        Err($err.into())
    };
}

/// Anchor's `error!(code)` builds an `anchor_lang::error::Error`; here the code is the error.
macro_rules! error {
    ($err:expr) => {
        $err
    };
}

pub(crate) use {err, error, require, require_eq, require_gt, require_gte, require_keys_eq};
