//! Solana lending markets where an LST can back a SOL loan: the inputs of an
//! LST loop (`lst_loop.rs`).
//!
//! - **Kamino Lend** (`api.kamino.finance`, keyless): `GET /markets/collateral-reserves`
//!   lists every (market, collateral mint, SOL-debt terms) row, including the
//!   correlated-asset elevation group's max LTV and liquidation LTV. `GET
//!   /kamino-market/{market}/reserves/metrics` gives the SOL reserve's borrow APY
//!   and totals. Values are fraction strings; rates are APY.
//! - **Jupiter Lend** (`api.jup.ag/lend/v1/borrow/vaults`, keyless, 0.5 req/s):
//!   one row per vault. LTVs are per-mille, `borrowRate` is APR in 0.01% units,
//!   `borrowable` is lamports.
//!
//! Both price the LSTs used here at the stake pool's exchange rate, not a market
//! price, so a DEX depeg alone does not liquidate a loop (verified 2026-10-01:
//! Kamino's JitoSOL/SOL and JupLend vault 5 both equal the Jito pool rate).

use anyhow::{Context, Result};
use serde::Serialize;
use serde_json::Value;
use std::collections::HashMap;

pub const WSOL_MINT: &str = "So11111111111111111111111111111111111111112";

/// One LST collateral against SOL debt on one market.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LendingMarket {
    pub venue: &'static str,
    /// Market address (Kamino) or vault id (JupLend).
    pub market: String,
    pub market_name: String,
    pub collateral_mint: String,
    pub max_ltv: f64,
    pub liquidation_ltv: f64,
    /// SOL borrow cost as APY.
    pub sol_borrow_apy: f64,
    /// How `sol_borrow_apy` was obtained from the venue's figure.
    pub rate_basis: &'static str,
    pub collateral_supply_apy: f64,
    /// SOL that can be borrowed now.
    pub borrowable_sol: Option<f64>,
    /// SOL borrowable before the SOL reserve passes `kink_utilization`, above
    /// which the rate curve steepens sharply. `None` when the venue does not expose it.
    pub borrowable_before_kink_sol: Option<f64>,
    pub sol_utilization: Option<f64>,
    pub liquidation_penalty: Option<f64>,
    pub oracle: String,
}

fn number(value: &Value) -> Option<f64> {
    match value {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.parse().ok(),
        _ => None,
    }
}

/// Kamino rows for SOL debt against LST collateral on `markets`, using the most
/// generous terms (the SOL elevation group) offered against the SOL reserve.
/// `metrics` maps market address -> `/reserves/metrics` array.
pub fn parse_kamino(
    collateral_reserves: &Value,
    metrics: &HashMap<String, Value>,
    kink_utilization: f64,
) -> Vec<LendingMarket> {
    let rows = collateral_reserves["collateralReserves"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let mut out = Vec::new();
    for row in rows.iter().filter(|row| row["debtTag"] == "sol") {
        let market = row["lendingMarket"].as_str().unwrap_or_default();
        let Some(reserves) = metrics.get(market).and_then(Value::as_array) else {
            continue;
        };
        let reserve = |address: &str| reserves.iter().find(|r| r["reserve"] == address);
        let collateral = row["collateralReserve"].as_str().unwrap_or_default();
        let best = row["borrowReserveTerms"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|term| {
                let debt = reserve(term["reserve"].as_str()?)?;
                (debt["liquidityTokenMint"] == WSOL_MINT).then_some((term, debt))
            })
            .max_by(|a, b| {
                let ltv = |t: &Value| number(&t["maxLtv"]).unwrap_or(0.0);
                ltv(a.0).total_cmp(&ltv(b.0))
            });
        let Some((term, sol)) = best else {
            continue;
        };
        let (Some(max_ltv), Some(liquidation_ltv), Some(borrow_apy)) = (
            number(&term["maxLtv"]),
            number(&term["liquidationLtv"]),
            number(&sol["borrowApy"]),
        ) else {
            continue;
        };
        let supply = number(&sol["totalSupply"]);
        let borrowed = number(&sol["totalBorrow"]);
        out.push(LendingMarket {
            venue: "kamino",
            market: market.to_owned(),
            market_name: row["lendingMarketName"]
                .as_str()
                .unwrap_or(market)
                .to_owned(),
            collateral_mint: row["collateralMint"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            max_ltv,
            liquidation_ltv,
            sol_borrow_apy: borrow_apy,
            rate_basis: "kamino borrowApy (APY)",
            collateral_supply_apy: reserve(collateral)
                .and_then(|r| number(&r["supplyApy"]))
                .unwrap_or(0.0),
            borrowable_sol: supply.zip(borrowed).map(|(s, b)| (s - b).max(0.0)),
            borrowable_before_kink_sol: supply
                .zip(borrowed)
                .map(|(s, b)| (s * kink_utilization - b).max(0.0)),
            sol_utilization: supply
                .zip(borrowed)
                .filter(|(s, _)| *s > 0.0)
                .map(|(s, b)| b / s),
            liquidation_penalty: None,
            oracle: "Scope: LST stake rate x SOL/USD".to_owned(),
        });
    }
    out
}

/// JupLend vaults that lend SOL against a collateral token.
pub fn parse_juplend(vaults: &Value) -> Vec<LendingMarket> {
    let rows = vaults.as_array().cloned().unwrap_or_default();
    rows.iter()
        .filter(|vault| vault["borrowToken"]["address"] == WSOL_MINT)
        .filter_map(|vault| {
            let per_mille = |key: &str| number(&vault[key]).map(|v| v / 1_000.0);
            let apr = number(&vault["borrowRate"])? / 10_000.0;
            Some(LendingMarket {
                venue: "juplend",
                market: vault["id"].to_string(),
                market_name: format!("JupLend vault {}", vault["id"]),
                collateral_mint: vault["supplyToken"]["address"].as_str()?.to_owned(),
                max_ltv: per_mille("collateralFactor")?,
                liquidation_ltv: per_mille("liquidationThreshold")?,
                // The documented figure is an APR; compounding continuously gives the
                // highest APY it can mean, so the loop's cost is not understated.
                sol_borrow_apy: apr.exp_m1(),
                rate_basis: "juplend borrowRate APR, converted assuming continuous compounding",
                collateral_supply_apy: number(&vault["supplyRate"]).unwrap_or(0.0) / 10_000.0,
                borrowable_sol: number(&vault["borrowable"]).map(|lamports| lamports / 1e9),
                borrowable_before_kink_sol: None,
                sol_utilization: None,
                liquidation_penalty: number(&vault["liquidationPenalty"]).map(|v| v / 10_000.0),
                oracle: vault["oracleSources"][0]["sourceType"]
                    .as_str()
                    .or_else(|| vault["oracleSources"][0]["source"].as_str())
                    .unwrap_or("unknown")
                    .to_owned(),
            })
        })
        .collect()
}

#[derive(Debug, Clone)]
pub struct LendingSources {
    pub kamino_url: String,
    pub kamino_markets: Vec<String>,
    pub juplend_url: String,
    pub kink_utilization: f64,
}

/// Fetches both venues. A venue that fails is left out and its error returned
/// beside the others, so one outage does not blank the board.
pub async fn fetch(
    http: &reqwest::Client,
    sources: &LendingSources,
) -> (Vec<LendingMarket>, Vec<String>) {
    let mut markets = Vec::new();
    let mut errors = Vec::new();
    match fetch_kamino(http, sources).await {
        Ok(found) => markets.extend(found),
        Err(error) => errors.push(format!("kamino: {error:#}")),
    }
    match get_json(http, &sources.juplend_url).await {
        Ok(vaults) => markets.extend(parse_juplend(&vaults)),
        Err(error) => errors.push(format!("juplend: {error:#}")),
    }
    (markets, errors)
}

async fn fetch_kamino(
    http: &reqwest::Client,
    sources: &LendingSources,
) -> Result<Vec<LendingMarket>> {
    let base = sources.kamino_url.trim_end_matches('/');
    let collateral = get_json(http, &format!("{base}/markets/collateral-reserves")).await?;
    let mut metrics = HashMap::new();
    for market in &sources.kamino_markets {
        let url = format!("{base}/kamino-market/{market}/reserves/metrics");
        metrics.insert(market.clone(), get_json(http, &url).await?);
    }
    Ok(parse_kamino(
        &collateral,
        &metrics,
        sources.kink_utilization,
    ))
}

async fn get_json(http: &reqwest::Client, url: &str) -> Result<Value> {
    http.get(url)
        .send()
        .await
        .with_context(|| format!("GET {url}"))?
        .error_for_status()
        .with_context(|| format!("GET {url}"))?
        .json()
        .await
        .with_context(|| format!("GET {url}: not JSON"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const MAIN: &str = "7u3HeHxYDLhnCoErrtycNokbQYbWGzLs6JSDqGAv5PfF";
    const SOL_RESERVE: &str = "d4A2prbA2whesmvHaL88BH6Ewn5N4bTSU2Ze8P6Bc4Q";
    const JITOSOL: &str = "J1toso1uCk3RLmjorhTtrVwY9HJ7X8V9yYac6Y7kGCPn";

    /// Trimmed from the live responses of 2026-10-01.
    fn kamino() -> (Value, HashMap<String, Value>) {
        let collateral = json!({"collateralReserves": [
            {"lendingMarket": MAIN, "lendingMarketName": "SOL/BTC Pool", "collateralReserve": "EVbyPKrHG6WBfm4dLxLMJpUDY43cCAcHSpV3KYjKsktW",
             "collateralMint": JITOSOL, "debtTag": "sol",
             "borrowReserveTerms": [
                {"reserve": SOL_RESERVE, "elevationGroup": 0, "maxLtv": "0.63", "liquidationLtv": "0.65"},
                {"reserve": SOL_RESERVE, "elevationGroup": 2, "maxLtv": "0.87", "liquidationLtv": "0.92"}]},
            {"lendingMarket": MAIN, "collateralReserve": "x", "collateralMint": JITOSOL, "debtTag": "stables",
             "borrowReserveTerms": [{"reserve": "usdc", "maxLtv": "0.7", "liquidationLtv": "0.75"}]},
            {"lendingMarket": "unconfigured", "collateralMint": JITOSOL, "debtTag": "sol", "borrowReserveTerms": []},
        ]});
        let metrics = HashMap::from([(
            MAIN.to_owned(),
            json!([
                {"reserve": SOL_RESERVE, "liquidityTokenMint": WSOL_MINT, "borrowApy": "0.07906", "supplyApy": "0.0609",
                 "totalSupply": "2316450.0", "totalBorrow": "2116435.0"},
                {"reserve": "EVbyPKrHG6WBfm4dLxLMJpUDY43cCAcHSpV3KYjKsktW", "liquidityTokenMint": JITOSOL, "borrowApy": "0", "supplyApy": "0.000004",
                 "totalSupply": "714544", "totalBorrow": "0"},
            ]),
        )]);
        (collateral, metrics)
    }

    #[test]
    fn kamino_takes_the_sol_elevation_group_and_the_sol_reserve_rate() {
        let (collateral, metrics) = kamino();
        let markets = parse_kamino(&collateral, &metrics, 0.9);
        assert_eq!(
            markets.len(),
            1,
            "stable-debt rows and unconfigured markets are skipped"
        );
        let m = &markets[0];
        assert_eq!(
            (m.max_ltv, m.liquidation_ltv),
            (0.87, 0.92),
            "elevation group 2, not the base 63%"
        );
        assert_eq!(m.sol_borrow_apy, 0.07906);
        assert_eq!(m.collateral_mint, JITOSOL);
        assert_eq!(m.borrowable_sol, Some(200_015.0));
        // 90% of 2,316,450 = 2,084,805 < 2,116,435 borrowed: already past the kink.
        assert_eq!(m.borrowable_before_kink_sol, Some(0.0));
        assert!((m.sol_utilization.unwrap() - 0.9137).abs() < 1e-3);
    }

    #[test]
    fn juplend_reads_per_mille_ltvs_and_converts_its_apr_conservatively() {
        let vaults = json!([
            {"id": 5, "supplyToken": {"address": JITOSOL}, "borrowToken": {"address": WSOL_MINT},
             "collateralFactor": "940", "liquidationThreshold": "950", "liquidationPenalty": "20",
             "borrowRate": "524", "supplyRate": "0", "borrowable": "3294632757847",
             "oracleSources": [{"source": "Jito4APyf642JPZPx3hGc6WWJ8zPKtRbRs4P815Awbb", "sourceType": "StakePool"}]},
            {"id": 9, "supplyToken": {"address": WSOL_MINT}, "borrowToken": {"address": "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v"},
             "collateralFactor": "800", "liquidationThreshold": "850", "borrowRate": "600"},
        ]);
        let markets = parse_juplend(&vaults);
        assert_eq!(markets.len(), 1, "only SOL-debt vaults");
        let m = &markets[0];
        assert_eq!((m.max_ltv, m.liquidation_ltv), (0.94, 0.95));
        assert!(
            (m.sol_borrow_apy - 0.0524_f64.exp_m1()).abs() < 1e-12 && m.sol_borrow_apy > 0.0524
        );
        assert!((m.borrowable_sol.unwrap() - 3_294.632757847).abs() < 1e-6);
        assert_eq!(m.liquidation_penalty, Some(0.002));
        assert_eq!(m.oracle, "StakePool");
    }
}
