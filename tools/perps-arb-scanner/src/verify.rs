//! Live cross-check of our venue quotes against Jupiter's router.
//!
//! Jupiter is asked for a direct, single-venue quote; we then load the exact pool
//! it used (`ammKey`) and price the same amount with our adapter. Differences come
//! from either a math bug or the two reads landing on different slots, so every
//! comparison reports both slots.

use crate::{atomic::PoolQuoter, sol_exec};
use crate::{
    meteora::RpcClient,
    solana_venues::{jupiter_direct_quote, load_pool, Pair, SolVenue},
};
use anyhow::{Context, Result};
use serde::Serialize;
use solana_sdk::{hash::Hash, pubkey::Pubkey};

#[derive(Debug, Serialize)]
pub struct Comparison {
    pub venue: String,
    pub pool: String,
    pub direction: String,
    pub amount_in: u64,
    pub ours: Option<u64>,
    pub jupiter: u64,
    pub difference: Option<i128>,
    pub difference_bps: Option<f64>,
    pub our_slot: u64,
    pub jupiter_slot: Option<u64>,
}

pub struct Request {
    pub venue: SolVenue,
    pub pair: Pair,
    /// True sells `amount_in` base for quote; false spends `amount_in` quote.
    pub base_to_quote: bool,
    pub amount_in: u64,
    pub jupiter_url: String,
}

pub async fn compare(
    rpc: &RpcClient,
    http: &reqwest::Client,
    request: &Request,
) -> Result<Comparison> {
    let pair = &request.pair;
    let (input, output) = if request.base_to_quote {
        (pair.base_mint, pair.quote_mint)
    } else {
        (pair.quote_mint, pair.base_mint)
    };
    let jupiter = jupiter_direct_quote(
        http,
        &request.jupiter_url,
        request.venue,
        &input,
        &output,
        request.amount_in,
    )
    .await?;
    let quoter = load_pool(rpc, request.venue, jupiter.pool, pair).await?;
    let ours = quoter.quote_exact_in(request.base_to_quote, request.amount_in);
    let difference = ours.map(|ours| i128::from(ours) - i128::from(jupiter.out_amount));
    Ok(Comparison {
        venue: quoter.venue().to_owned(),
        pool: jupiter.pool.to_string(),
        direction: if request.base_to_quote {
            "base_to_quote"
        } else {
            "quote_to_base"
        }
        .to_owned(),
        amount_in: request.amount_in,
        ours,
        jupiter: jupiter.out_amount,
        difference,
        difference_bps: difference.map(|d| d as f64 / jupiter.out_amount.max(1) as f64 * 10_000.0),
        our_slot: quoter.observed_slot(),
        jupiter_slot: jupiter.context_slot,
    })
}

/// A leg compared with its keyless mainnet simulation.
#[derive(Debug, Serialize)]
pub struct LegProbe {
    pub amount_in: u64,
    pub ours: u64,
    pub simulated: u64,
    pub exact: bool,
    pub simulated_slot: Option<u64>,
    pub units_consumed: Option<u64>,
    pub tx_bytes: usize,
    pub error: Option<serde_json::Value>,
    /// Last program logs when the simulation failed.
    pub logs_tail: Vec<String>,
}

/// Buy with `quote_in`, and separately sell the base that buy returns, each simulated
/// on current state as `trader` (signature checks off; nothing is signed or sent).
/// The sell needs the trader to already hold that much base.
#[derive(Debug, Serialize)]
pub struct SwapProbe {
    pub venue: String,
    pub pool: String,
    pub our_slot: u64,
    pub buy: LegProbe,
    pub sell: LegProbe,
}

/// Mint owners are the token programs the trader's associated accounts use.
pub async fn trader_for(rpc: &RpcClient, owner: Pubkey, pair: &Pair) -> Result<sol_exec::Trader> {
    crate::sol_dry_run::trader(rpc, &owner.to_string(), pair.base_mint, pair.quote_mint).await
}

async fn probe_leg(
    rpc: &RpcClient,
    http: &reqwest::Client,
    quoter: &dyn PoolQuoter,
    trader: &sol_exec::Trader,
    base_to_quote: bool,
    amount_in: u64,
) -> Result<LegProbe> {
    let ours = quoter
        .quote_exact_in(base_to_quote, amount_in)
        .context("our quote failed")?;
    let mut instructions = sol_exec::compute_budget(1_000_000, 1).to_vec();
    for side in [trader.base, trader.quote] {
        instructions.push(sol_exec::create_ata_idempotent(
            &trader.owner,
            &trader.owner,
            &side.mint,
            &side.program,
        ));
    }
    // Minimum output of 1 (Pump rejects 0): the probe measures what the program pays out.
    instructions.push(quoter.swap_instruction(trader, base_to_quote, amount_in, 1)?);
    let transaction = sol_exec::compile(&trader.owner, &instructions, &[], Hash::default())?;
    let encoded = sol_exec::to_base64(&transaction)?;
    let simulation = sol_exec::simulate(http, rpc.url(), &encoded).await?;
    let (_, _, _, output) = trader.legs(base_to_quote);
    let simulated = simulation.credited_to(&output);
    Ok(LegProbe {
        amount_in,
        ours,
        simulated,
        exact: simulation.ok && simulated == ours,
        simulated_slot: simulation.slot,
        units_consumed: simulation.units_consumed,
        tx_bytes: bincode::serialize(&transaction)?.len(),
        logs_tail: if simulation.ok {
            Vec::new()
        } else {
            simulation
                .logs
                .iter()
                .rev()
                .take(6)
                .rev()
                .cloned()
                .collect()
        },
        error: simulation.error,
    })
}

pub async fn probe_swaps(
    rpc: &RpcClient,
    http: &reqwest::Client,
    quoter: &dyn PoolQuoter,
    trader: &sol_exec::Trader,
    quote_in: u64,
) -> Result<SwapProbe> {
    let buy = probe_leg(rpc, http, quoter, trader, false, quote_in).await?;
    let sell = probe_leg(rpc, http, quoter, trader, true, buy.ours).await?;
    Ok(SwapProbe {
        venue: quoter.venue().to_owned(),
        pool: quoter.pool_address(),
        our_slot: quoter.observed_slot(),
        buy,
        sell,
    })
}
