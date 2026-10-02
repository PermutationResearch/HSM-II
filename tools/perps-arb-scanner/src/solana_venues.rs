//! The Solana venues we quote exactly, how to load a pool of each, and how to
//! ask Jupiter which pool it would route through on a given venue.

use crate::{atomic::PoolQuoter, meteora::RpcClient};
use anyhow::{bail, ensure, Context, Result};
use clap::ValueEnum;
use serde::Deserialize;
use serde_json::Value;
use solana_sdk::pubkey::Pubkey;
use std::str::FromStr;

pub const JUPITER_QUOTE_URL: &str = "https://lite-api.jup.ag/swap/v1/quote";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, ValueEnum, Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SolVenue {
    MeteoraDlmm,
    PumpAmm,
    RaydiumCpmm,
    RaydiumClmm,
    OrcaWhirlpool,
}

impl SolVenue {
    pub const ALL: [SolVenue; 5] = [
        SolVenue::MeteoraDlmm,
        SolVenue::PumpAmm,
        SolVenue::RaydiumCpmm,
        SolVenue::RaydiumClmm,
        SolVenue::OrcaWhirlpool,
    ];

    /// Labels from `lite-api.jup.ag/swap/v1/program-id-to-label`.
    pub fn jupiter_label(self) -> &'static str {
        match self {
            Self::MeteoraDlmm => "Meteora DLMM",
            Self::PumpAmm => "Pump.fun Amm",
            Self::RaydiumCpmm => "Raydium CP",
            Self::RaydiumClmm => "Raydium CLMM",
            Self::OrcaWhirlpool => "Whirlpool",
        }
    }
}

/// Mints and decimals of the pair a pool is priced against.
#[derive(Debug, Clone, Copy)]
pub struct Pair {
    pub base_mint: Pubkey,
    pub quote_mint: Pubkey,
    pub base_decimals: u8,
    pub quote_decimals: u8,
}

/// DLMM bin arrays loaded per swap direction.
const DLMM_BIN_ARRAYS_PER_DIRECTION: u8 = 8;

pub async fn load_pool(
    rpc: &RpcClient,
    venue: SolVenue,
    pool: Pubkey,
    pair: &Pair,
) -> Result<Box<dyn PoolQuoter>> {
    Ok(match venue {
        SolVenue::PumpAmm => Box::new(rpc.load_pump_pool(pool, &pair.base_mint).await?),
        SolVenue::RaydiumCpmm => Box::new(rpc.load_cpmm_pool(pool, &pair.base_mint).await?),
        SolVenue::RaydiumClmm => Box::new(rpc.load_raydium_clmm_pool(pool, &pair.base_mint).await?),
        SolVenue::OrcaWhirlpool => Box::new(rpc.load_whirlpool(pool, &pair.base_mint).await?),
        SolVenue::MeteoraDlmm => Box::new(
            rpc.load_dlmm_pool(
                &pool.to_string(),
                &pair.base_mint.to_string(),
                &pair.quote_mint.to_string(),
                pair.base_decimals,
                pair.quote_decimals,
                DLMM_BIN_ARRAYS_PER_DIRECTION,
            )
            .await?,
        ),
    })
}

/// Jupiter's single-pool quote on one venue: the pool it chose, its output, and its slot.
pub struct DirectQuote {
    pub pool: Pubkey,
    pub out_amount: u64,
    pub context_slot: Option<u64>,
}

pub async fn jupiter_direct_quote(
    http: &reqwest::Client,
    url: &str,
    venue: SolVenue,
    input_mint: &Pubkey,
    output_mint: &Pubkey,
    amount: u64,
) -> Result<DirectQuote> {
    let response: Value = http
        .get(url)
        .query(&[
            ("inputMint", input_mint.to_string()),
            ("outputMint", output_mint.to_string()),
            ("amount", amount.to_string()),
            ("dexes", venue.jupiter_label().to_owned()),
            ("onlyDirectRoutes", "true".to_owned()),
            ("slippageBps", "50".to_owned()),
        ])
        .send()
        .await
        .context("Jupiter quote request")?
        .json()
        .await
        .context("Jupiter quote response")?;
    if let Some(error) = response.get("error") {
        bail!("Jupiter returned an error: {error}");
    }
    let plan = response
        .get("routePlan")
        .and_then(Value::as_array)
        .context("Jupiter response has no routePlan")?;
    ensure!(
        plan.len() == 1,
        "Jupiter returned a {}-hop route; need a single pool",
        plan.len()
    );
    let swap = &plan[0]["swapInfo"];
    Ok(DirectQuote {
        pool: Pubkey::from_str(swap["ammKey"].as_str().context("no ammKey")?)?,
        out_amount: swap["outAmount"]
            .as_str()
            .context("no outAmount")?
            .parse()?,
        context_slot: response.get("contextSlot").and_then(Value::as_u64),
    })
}

/// Address lookup tables Jupiter's router uses for its direct route on `venue`:
/// public tables that already list that venue's pool accounts. Discovery only.
pub async fn jupiter_lookup_tables(
    http: &reqwest::Client,
    quote_url: &str,
    venue: SolVenue,
    input_mint: &Pubkey,
    output_mint: &Pubkey,
    amount: u64,
    user: &Pubkey,
) -> Result<Vec<Pubkey>> {
    let quote: Value = http
        .get(quote_url)
        .query(&[
            ("inputMint", input_mint.to_string()),
            ("outputMint", output_mint.to_string()),
            ("amount", amount.to_string()),
            ("dexes", venue.jupiter_label().to_owned()),
            ("onlyDirectRoutes", "true".to_owned()),
            ("slippageBps", "50".to_owned()),
        ])
        .send()
        .await
        .context("Jupiter quote request")?
        .json()
        .await
        .context("Jupiter quote response")?;
    if let Some(error) = quote.get("error") {
        bail!("Jupiter returned an error: {error}");
    }
    let instructions_url = quote_url
        .strip_suffix("/quote")
        .map(|base| format!("{base}/swap-instructions"))
        .context("Jupiter quote URL does not end in /quote")?;
    let response: Value = http
        .post(instructions_url)
        .json(&serde_json::json!({"quoteResponse": quote, "userPublicKey": user.to_string()}))
        .send()
        .await
        .context("Jupiter swap-instructions request")?
        .json()
        .await
        .context("Jupiter swap-instructions response")?;
    response
        .get("addressLookupTableAddresses")
        .and_then(Value::as_array)
        .context("Jupiter response has no addressLookupTableAddresses")?
        .iter()
        .map(|key| Ok(Pubkey::from_str(key.as_str().context("lookup table key")?)?))
        .collect()
}
