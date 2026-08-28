//! Platform Gateways for HSM-II
//!
//! Connects to Telegram and other messaging platforms.

pub mod telegram;

pub use telegram::{RealTelegramBot, TelegramConfig};
