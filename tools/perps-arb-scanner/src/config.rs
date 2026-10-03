use crate::stocks::StocksConfig;
use anyhow::{bail, ensure, Context, Result};
use rust_decimal::Decimal;
use serde::Deserialize;
use solana_sdk::pubkey::Pubkey;
use std::{collections::HashSet, fs, path::Path, str::FromStr};

/// Every section is optional; missing ones fall back to the built-in read-only defaults.
#[derive(Debug, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub backpack: BackpackConfig,
    pub solana: SolanaConfig,
    pub costs: CostConfig,
    pub scanner: ScannerConfig,
    pub markets: Vec<MarketConfig>,
    /// Robinhood Chain stock-token lane (`--lanes stocks`).
    pub stocks: Option<StocksConfig>,
    /// Solana atomic pool↔pool lane (`--lanes solana-atomic`).
    pub solana_atomic: Option<crate::solana_atomic::SolanaAtomicConfig>,
    /// Hyperliquid paper market maker (`--lanes hl-mm`).
    pub hl_mm: Option<crate::hl_mm::HlMmConfig>,
    /// LST strategies (`--lanes lst-carry`).
    pub lst_carry: Option<crate::lst_carry::LstCarryConfig>,
    /// Stake-for-access API keys (`[access]`, src/access.rs).
    pub access: Option<crate::access::AccessConfig>,
    /// Fronts the Robinhood Chain data service (`[gateway]`, src/gateway.rs).
    pub gateway: Option<crate::gateway::GatewayConfig>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self::test_defaults()
    }
}

#[derive(Debug, Deserialize)]
pub struct BackpackConfig {
    #[serde(default = "default_rest_url")]
    pub rest_url: String,
    #[serde(default = "default_ws_url")]
    pub ws_url: String,
    /// This fee is account-specific and cannot be inferred from public depth.
    /// When omitted, the scanner reports gross candidates and break-even fee data.
    #[serde(default)]
    pub taker_fee_bps: Option<String>,
    #[serde(default = "default_depth_limit")]
    pub depth_limit: u16,
}

#[derive(Debug, Deserialize)]
pub struct SolanaConfig {
    #[serde(default = "default_rpc_url")]
    pub rpc_url: String,
    #[serde(default = "default_state_poll_ms")]
    pub state_poll_ms: u64,
    #[serde(default = "default_state_max_age_ms")]
    pub state_max_age_ms: u64,
    #[serde(default = "default_bin_arrays")]
    pub bin_arrays_per_direction: u8,
    #[serde(default = "default_max_auto_discovered_pools")]
    pub max_auto_discovered_pools: u8,
}

#[derive(Debug, Deserialize)]
pub struct CostConfig {
    /// All costs are denominated in each market's quote token.
    #[serde(default)]
    pub network_fee_quote: Option<String>,
    #[serde(default)]
    pub priority_fee_quote: Option<String>,
    #[serde(default)]
    pub tip_quote: Option<String>,
    #[serde(default)]
    pub safety_buffer_quote: Option<String>,
    #[serde(default)]
    pub minimum_profit_quote: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct ScannerConfig {
    #[serde(default = "default_scan_interval_ms")]
    pub scan_interval_ms: u64,
    #[serde(default = "default_book_max_age_ms")]
    pub book_max_age_ms: u64,
    #[serde(default = "default_event_max_age_ms")]
    pub event_max_age_ms: u64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MarketConfig {
    pub symbol: String,
    pub base_symbol: String,
    pub quote_symbol: String,
    pub base_decimals: u8,
    pub quote_decimals: u8,
    pub base_mint: String,
    pub quote_mint: String,
    pub trade_sizes_base: Vec<String>,
    #[serde(default)]
    pub pools: Vec<PoolConfig>,
    /// Also evaluate the edge-maximizing size in this range, per pool and direction.
    #[serde(default)]
    pub size_search: Option<SizeSearch>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SizeSearch {
    pub min_base: String,
    pub max_base: String,
    #[serde(default = "default_grid_points")]
    pub grid_points: usize,
}

fn default_grid_points() -> usize {
    24
}

#[derive(Debug, Clone, Deserialize)]
pub struct PoolConfig {
    pub address: String,
}

impl AppConfig {
    pub fn test_defaults() -> Self {
        Self {
            backpack: BackpackConfig {
                rest_url: default_rest_url(),
                ws_url: default_ws_url(),
                taker_fee_bps: None,
                depth_limit: default_depth_limit(),
            },
            solana: SolanaConfig {
                rpc_url: default_rpc_url(),
                state_poll_ms: 2_000,
                state_max_age_ms: 5_000,
                bin_arrays_per_direction: default_bin_arrays(),
                max_auto_discovered_pools: default_max_auto_discovered_pools(),
            },
            costs: CostConfig {
                network_fee_quote: None,
                priority_fee_quote: None,
                tip_quote: None,
                safety_buffer_quote: None,
                minimum_profit_quote: None,
            },
            scanner: ScannerConfig {
                scan_interval_ms: default_scan_interval_ms(),
                book_max_age_ms: default_book_max_age_ms(),
                event_max_age_ms: default_event_max_age_ms(),
            },
            markets: vec![MarketConfig {
                symbol: "SOL_USDC".to_owned(),
                base_symbol: "SOL".to_owned(),
                quote_symbol: "USDC".to_owned(),
                base_decimals: 9,
                quote_decimals: 6,
                base_mint: "So11111111111111111111111111111111111111112".to_owned(),
                quote_mint: "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v".to_owned(),
                trade_sizes_base: vec!["0.05".to_owned(), "0.1".to_owned(), "0.25".to_owned()],
                pools: Vec::new(),
                size_search: None,
            }],
            stocks: None,
            solana_atomic: None,
            hl_mm: None,
            lst_carry: None,
            access: None,
            gateway: None,
        }
    }

    pub fn load(path: &Path) -> Result<Self> {
        let source = fs::read_to_string(path)
            .with_context(|| format!("reading config {}", path.display()))?;
        // Lane-specific validation runs when each lane starts, so a stocks-only
        // config does not have to satisfy the Solana lane's rules.
        toml::from_str(&source).with_context(|| format!("parsing config {}", path.display()))
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(!self.markets.is_empty(), "configure at least one market");
        ensure!(
            [5, 10, 20, 50, 100, 500, 1000, 5000].contains(&self.backpack.depth_limit),
            "backpack.depth_limit must be one of 5, 10, 20, 50, 100, 500, 1000, or 5000 (5000 omits the limit parameter)"
        );
        ensure!(
            self.solana.state_poll_ms >= 100,
            "solana.state_poll_ms must be at least 100 ms"
        );
        ensure!(
            self.solana.state_max_age_ms > 0,
            "solana.state_max_age_ms must be positive"
        );
        ensure!(
            (1..=47).contains(&self.solana.bin_arrays_per_direction),
            "solana.bin_arrays_per_direction must be between 1 and 47"
        );
        ensure!(
            (1..=10).contains(&self.solana.max_auto_discovered_pools),
            "solana.max_auto_discovered_pools must be between 1 and 10"
        );
        ensure!(
            self.scanner.scan_interval_ms >= 10,
            "scanner.scan_interval_ms must be at least 10 ms"
        );
        ensure!(
            self.scanner.book_max_age_ms > 0,
            "scanner.book_max_age_ms must be positive"
        );
        ensure!(
            self.scanner.event_max_age_ms > 0,
            "scanner.event_max_age_ms must be positive"
        );

        if let Some(fee) = &self.backpack.taker_fee_bps {
            let fee = parse_nonnegative(fee, "backpack.taker_fee_bps")?;
            ensure!(
                fee < Decimal::from(10_000),
                "backpack.taker_fee_bps must be below 10000"
            );
        }
        for (key, value) in [
            ("costs.network_fee_quote", &self.costs.network_fee_quote),
            ("costs.priority_fee_quote", &self.costs.priority_fee_quote),
            ("costs.tip_quote", &self.costs.tip_quote),
            ("costs.safety_buffer_quote", &self.costs.safety_buffer_quote),
            (
                "costs.minimum_profit_quote",
                &self.costs.minimum_profit_quote,
            ),
        ] {
            if let Some(value) = value {
                parse_nonnegative(value, key)?;
            }
        }

        let quote = self.markets[0].quote_symbol.as_str();
        let mut symbols = HashSet::new();
        for market in &self.markets {
            ensure!(
                symbols.insert(market.symbol.to_ascii_uppercase()),
                "duplicate market symbol {}",
                market.symbol
            );
            ensure!(
                market.quote_symbol == quote,
                "all markets must use the same quote token because costs are shared"
            );
            ensure!(
                market.base_decimals <= 18 && market.quote_decimals <= 18,
                "token decimals above 18 are unsupported for {}",
                market.symbol
            );
            ensure!(
                !market.trade_sizes_base.is_empty(),
                "{} needs at least one trade size",
                market.symbol
            );
            let base_mint = Pubkey::from_str(&market.base_mint)
                .with_context(|| format!("invalid base mint for {}", market.symbol))?;
            let quote_mint = Pubkey::from_str(&market.quote_mint)
                .with_context(|| format!("invalid quote mint for {}", market.symbol))?;
            ensure!(
                base_mint != quote_mint,
                "base and quote mint must differ for {}",
                market.symbol
            );
            for size in &market.trade_sizes_base {
                let parsed = parse_nonnegative(size, "trade_sizes_base")?;
                ensure!(
                    parsed > Decimal::ZERO,
                    "trade sizes must be positive for {}",
                    market.symbol
                );
                ensure!(
                    to_raw_amount(parsed, market.base_decimals).is_some(),
                    "trade size {size} has more precision than {} supports",
                    market.base_symbol
                );
            }
            if let Some(search) = &market.size_search {
                let lo = parse_nonnegative(&search.min_base, "size_search.min_base")?;
                let hi = parse_nonnegative(&search.max_base, "size_search.max_base")?;
                ensure!(
                    lo > Decimal::ZERO && hi >= lo,
                    "{}: size_search needs 0 < min_base <= max_base",
                    market.symbol
                );
                ensure!(
                    to_raw_amount(lo, market.base_decimals).is_some()
                        && to_raw_amount(hi, market.base_decimals).is_some(),
                    "{}: size_search bounds exceed {} precision",
                    market.symbol,
                    market.base_symbol
                );
                ensure!(
                    (2..=256).contains(&search.grid_points),
                    "size_search.grid_points must be 2..=256"
                );
            }
            let mut pools = HashSet::new();
            for pool in &market.pools {
                let key = Pubkey::from_str(&pool.address)
                    .with_context(|| format!("invalid pool address for {}", market.symbol))?;
                ensure!(
                    pools.insert(key),
                    "duplicate pool {} for {}",
                    pool.address,
                    market.symbol
                );
            }
        }
        if self.backpack.rest_url.trim().is_empty() || self.backpack.ws_url.trim().is_empty() {
            bail!("Backpack REST and WebSocket URLs must not be empty");
        }
        ensure!(
            !self.solana.rpc_url.trim().is_empty(),
            "solana.rpc_url must not be empty"
        );
        Ok(())
    }
}

pub fn parse_nonnegative(raw: &str, name: &str) -> Result<Decimal> {
    let value =
        Decimal::from_str(raw).with_context(|| format!("{name} must be a decimal number"))?;
    ensure!(value >= Decimal::ZERO, "{name} must not be negative");
    Ok(value)
}

pub fn to_raw_amount(amount: Decimal, decimals: u8) -> Option<u64> {
    let scale = Decimal::from(10_u64.checked_pow(decimals.into())?);
    let raw = amount.checked_mul(scale)?;
    if raw.fract() != Decimal::ZERO || raw < Decimal::ZERO {
        return None;
    }
    use rust_decimal::prelude::ToPrimitive;
    raw.to_u64()
}

pub fn from_raw_amount(raw: u64, decimals: u8) -> Decimal {
    Decimal::from(raw) / Decimal::from(10_u64.pow(decimals.into()))
}

fn default_rest_url() -> String {
    "https://api.backpack.exchange".to_owned()
}

fn default_rpc_url() -> String {
    std::env::var("SOLANA_RPC_URL")
        .ok()
        .filter(|url| !url.trim().is_empty())
        .unwrap_or_else(|| "https://api.mainnet-beta.solana.com".to_owned())
}

fn default_ws_url() -> String {
    "wss://ws.backpack.exchange".to_owned()
}

fn default_depth_limit() -> u16 {
    1000
}

fn default_state_poll_ms() -> u64 {
    2_000
}

fn default_state_max_age_ms() -> u64 {
    5_000
}

fn default_bin_arrays() -> u8 {
    8
}

fn default_max_auto_discovered_pools() -> u8 {
    2
}

fn default_scan_interval_ms() -> u64 {
    50
}

fn default_book_max_age_ms() -> u64 {
    2_000
}

fn default_event_max_age_ms() -> u64 {
    2_000
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shipped_example_config_parses_and_validates() {
        let config: AppConfig =
            toml::from_str(include_str!("../config.example.toml")).expect("example config parses");
        config.validate().expect("example Solana section validates");
        let stocks = config
            .stocks
            .expect("example config has a [stocks] section");
        assert_eq!(stocks.symbols, ["AAPL", "NVDA", "TSLA", "SPY"]);
        assert_eq!(
            stocks.costs.rh_gas_usd, None,
            "costs stay unset until the operator verifies them"
        );
    }

    #[test]
    fn stocks_only_config_needs_no_solana_sections() {
        let config: AppConfig = toml::from_str("[stocks]\nsymbols = [\"AAPL\"]\n").unwrap();
        assert_eq!(config.stocks.unwrap().symbols, ["AAPL"]);
        assert_eq!(
            config.markets[0].symbol, "SOL_USDC",
            "Solana falls back to its defaults"
        );
    }
}
