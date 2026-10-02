//! Dry-run executor for Robinhood Chain atomic pool↔pool routes.
//!
//! Every atomic route the stocks lane publishes arrives here with the two pools
//! it was quoted on. The executor encodes the exact `PoolArbExecutor.execute`
//! call and simulates it with `eth_call` at the block the route was quoted on.
//! The contract is not deployed: the call places its runtime code at a fixed
//! address for that one simulation (a state override). The executor needs no
//! inventory, so no funded wallet is involved either. Nothing is signed and
//! nothing is sent.
//!
//! `minProfit` is the configured gas cost, never zero. A route whose profit is
//! positive but below it reverts with `InsufficientProfit(profit, minProfit)`,
//! which still reports the exact on-chain profit, so every simulated route can be
//! compared with the quoted gross edge.

use crate::{
    evm::{self, EvmRpc, PoolRef},
    radar::Radar,
    wal::{now_ns, EventBody, Sequencer},
};
use alloy_primitives::{Address, Bytes, U256};
use alloy_sol_types::{sol, SolCall, SolError, SolValue};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{str::FromStr, sync::Arc, time::Duration};
use tokio::sync::mpsc;

pub const HEALTH_KEY: &str = "rh exec dry-run";
/// Where the simulation places the executor's code. No contract lives here.
const EXECUTOR_ADDRESS: &str = "0x00000000000000000000000000000000000a7b02";
/// `forge build` output of `contracts/src/PoolArbExecutor.sol` (solc 0.8.30).
const CREATION_CODE: &str = include_str!("../contracts/artifacts/PoolArbExecutor.creation.hex");

sol! {
    #[derive(Debug, PartialEq, Eq)]
    struct PoolKey {
        address currency0;
        address currency1;
        uint24 fee;
        int24 tickSpacing;
        address hooks;
    }
    #[derive(Debug, PartialEq, Eq)]
    struct Leg {
        bool isV4;
        address v3Pool;
        PoolKey key;
    }
    #[derive(Debug, PartialEq, Eq)]
    struct Route {
        address quote;
        address token;
        uint256 tokenAmount;
        Leg buy;
        Leg sell;
        uint256 minProfit;
        uint256 deadline;
    }
    function execute(Route route) external returns (uint256 profit);
    error NotOwner();
    error NotPoolManager();
    error UnexpectedCallback();
    error Expired();
    error UnsupportedRoute();
    error Unprofitable();
    error InsufficientProfit(uint256 profit, uint256 minProfit);
    error TransferFailed();
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct RhExecDryRunConfig {
    pub enabled: bool,
    /// `msg.sender` of the simulation and the executor's `owner`. Any address
    /// works: the call is never signed and the executor holds no funds.
    pub owner: String,
    /// USDG the route must gain on-chain. Falls back to `costs.rh_gas_usd`;
    /// the lane refuses to start the executor when neither is set.
    pub min_profit_usdg: Option<String>,
    /// Seconds after the quote block's time that `deadline` allows.
    pub deadline_secs: u64,
    /// Simulations per minute; routes beyond the budget are dropped, not queued.
    pub max_per_minute: u32,
}

impl Default for RhExecDryRunConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            owner: "0x00000000000000000000000000000000000a7b01".to_owned(),
            min_profit_usdg: None,
            deadline_secs: 30,
            max_per_minute: 20,
        }
    }
}

/// An atomic route as the stocks lane priced it.
#[derive(Debug, Clone)]
pub struct RhExecCandidate {
    pub route_key: String,
    pub symbol: String,
    pub buy_venue: String,
    pub sell_venue: String,
    pub token: Address,
    pub quote: Address,
    pub token_amount: U256,
    pub buy: PoolRef,
    pub sell: PoolRef,
    /// Quoted `sell_proceeds - buy_cost` in raw USDG units (6 decimals).
    pub quoted_gross: u128,
    /// L2 block the quotes were read at; the simulation runs at the same block.
    pub block: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// `execute` returned; the route clears `minProfit`.
    Profitable,
    /// Positive profit below `minProfit` (`InsufficientProfit`).
    BelowMinProfit,
    /// Zero or negative profit (`Unprofitable`).
    Unprofitable,
    /// Any other revert or RPC failure.
    Failed,
}

#[derive(Debug, Clone, Serialize)]
pub struct RhExecRecord {
    pub route_key: String,
    pub symbol: String,
    pub buy_venue: String,
    pub sell_venue: String,
    pub token_amount: String,
    pub block: u64,
    pub outcome: Outcome,
    pub quoted_gross: u128,
    /// On-chain profit in raw USDG, when the revert or return reports it.
    pub simulated_profit: Option<u128>,
    pub min_profit: u128,
    /// `eth_estimateGas` for the same call with `minProfit = 1`, when it can land.
    pub gas_estimate: Option<u64>,
    pub calldata_bytes: usize,
    pub error: Option<String>,
}

impl RhExecRecord {
    pub fn questdb_line(&self, timestamp_ns: u64) -> Option<String> {
        use crate::questdb::Field;
        let int = |value: u128| Field::Int(i64::try_from(value).unwrap_or(i64::MAX));
        let outcome = serde_json::to_value(self.outcome).ok()?;
        crate::questdb::line(
            "rh_exec_dry_runs",
            &[
                ("symbol", &self.symbol),
                ("buy_venue", &self.buy_venue),
                ("sell_venue", &self.sell_venue),
                ("outcome", outcome.as_str()?),
            ],
            &[
                ("route_key", Field::Str(self.route_key.clone())),
                ("token_amount", Field::Str(self.token_amount.clone())),
                ("block", int(u128::from(self.block))),
                ("quoted_gross", int(self.quoted_gross)),
                (
                    "simulated_profit",
                    Field::Int(
                        self.simulated_profit
                            .map_or(-1, |p| i64::try_from(p).unwrap_or(i64::MAX)),
                    ),
                ),
                ("min_profit", int(self.min_profit)),
                (
                    "gas_estimate",
                    int(u128::from(self.gas_estimate.unwrap_or(0))),
                ),
                ("calldata_bytes", int(self.calldata_bytes as u128)),
                ("error", Field::Str(self.error.clone().unwrap_or_default())),
            ],
            timestamp_ns,
        )
    }
}

/// Everything the executor needs besides the candidate.
struct Executor {
    rpc: EvmRpc,
    owner: Address,
    runtime_code: Bytes,
    min_profit: u128,
    deadline_secs: u64,
}

/// Starts the executor; the returned sender accepts candidates without blocking.
/// `min_profit` is in raw USDG units and must be positive.
pub async fn spawn(
    config: RhExecDryRunConfig,
    min_profit: u128,
    rpc: EvmRpc,
    radar: Arc<Radar>,
    sequencer: Option<Sequencer>,
    lines: Option<mpsc::Sender<String>>,
) -> Result<mpsc::Sender<RhExecCandidate>> {
    ensure!(min_profit > 0, "min_profit must be positive");
    let owner = Address::from_str(&config.owner).context("exec_dry_run.owner")?;
    let manager = Address::from_str(evm::POOL_MANAGER)?;
    let runtime_code = runtime_code(&rpc, owner, manager).await?;
    let executor = Executor {
        rpc,
        owner,
        runtime_code,
        min_profit,
        deadline_secs: config.deadline_secs,
    };
    let (sender, mut receiver) = mpsc::channel::<RhExecCandidate>(8);
    tokio::spawn(async move {
        let spacing = Duration::from_millis(60_000 / u64::from(config.max_per_minute.max(1)));
        let mut pace = tokio::time::interval(spacing);
        pace.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut count: u64 = 0;
        radar.set_health(HEALTH_KEY, true, "waiting for an atomic route");
        while let Some(candidate) = receiver.recv().await {
            pace.tick().await;
            count += 1;
            let record = executor.dry_run(&candidate).await;
            publish(&radar, sequencer.as_ref(), lines.as_ref(), count, &record);
        }
    });
    Ok(sender)
}

/// Health line, QuestDB row and WAL observation for one finished dry run.
fn publish(
    radar: &Radar,
    sequencer: Option<&Sequencer>,
    lines: Option<&mpsc::Sender<String>>,
    count: u64,
    record: &RhExecRecord,
) {
    let profit = record
        .simulated_profit
        .map_or_else(|| "n/a".to_owned(), |p| p.to_string());
    radar.record_dry_run("robinhood_chain", json!(record));
    radar.set_health(
        HEALTH_KEY,
        record.outcome != Outcome::Failed,
        format!(
            "#{count} {}: {:?} (quoted {} / simulated {profit} raw USDG, block {})",
            record.route_key, record.outcome, record.quoted_gross, record.block
        ),
    );
    if let (Some(lines), Some(line)) = (lines, record.questdb_line(now_ns())) {
        let _ = lines.try_send(line);
    }
    if let Some(sequencer) = sequencer {
        sequencer.record(
            crate::stocks::LANE,
            record.block,
            EventBody::Observation {
                kind: "rh_exec_dry_run".to_owned(),
                json: json!({"record": record}).to_string(),
            },
        );
    }
}

/// The executor's runtime code with `owner` and `manager` filled in: the return
/// value of simulating its deployment, so immutables are set by the constructor
/// itself rather than patched into the bytecode here.
async fn runtime_code(rpc: &EvmRpc, owner: Address, manager: Address) -> Result<Bytes> {
    let mut data = Bytes::from_str(CREATION_CODE.trim())
        .context("embedded creation code is not hex")?
        .to_vec();
    data.extend((owner, manager).abi_encode_params());
    let value = rpc
        .request(
            "eth_call",
            json!([{"from": owner.to_string(), "data": format!("0x{}", evm::hex_encode(&data))}, "latest"]),
        )
        .await
        .context("simulating the executor deployment")?;
    let code = Bytes::from_str(value.as_str().context("eth_call result is not a string")?)?;
    ensure!(!code.is_empty(), "executor deployment returned no code");
    Ok(code)
}

impl Executor {
    async fn dry_run(&self, candidate: &RhExecCandidate) -> RhExecRecord {
        let mut record = RhExecRecord {
            route_key: candidate.route_key.clone(),
            symbol: candidate.symbol.clone(),
            buy_venue: candidate.buy_venue.clone(),
            sell_venue: candidate.sell_venue.clone(),
            token_amount: candidate.token_amount.to_string(),
            block: candidate.block,
            outcome: Outcome::Failed,
            quoted_gross: candidate.quoted_gross,
            simulated_profit: None,
            min_profit: self.min_profit,
            gas_estimate: None,
            calldata_bytes: 0,
            error: None,
        };
        if let Err(error) = self.simulate(candidate, &mut record).await {
            record.outcome = Outcome::Failed;
            record.error = Some(format!("{error:#}"));
        }
        record
    }

    async fn simulate(&self, candidate: &RhExecCandidate, record: &mut RhExecRecord) -> Result<()> {
        let block = format!("0x{:x}", candidate.block);
        let header = self
            .rpc
            .request("eth_getBlockByNumber", json!([block, false]))
            .await?;
        let timestamp =
            evm::parse_quantity(header.get("timestamp").context("block has no timestamp")?)?;
        let deadline = timestamp + self.deadline_secs;
        let route = build_route(candidate, self.min_profit, deadline)?;
        let data = executeCall { route }.abi_encode();
        record.calldata_bytes = data.len();
        let outcome = self.call(&data, &block, "eth_call").await?;
        match outcome {
            Ok(value) => {
                let raw =
                    Bytes::from_str(value.as_str().context("eth_call result is not a string")?)?;
                let profit = executeCall::abi_decode_returns(&raw)?;
                record.outcome = Outcome::Profitable;
                record.simulated_profit = Some(u128::try_from(profit)?);
            }
            Err(error) => {
                let (outcome, profit, message) = classify_revert(&error);
                record.outcome = outcome;
                record.simulated_profit = profit;
                record.error = message;
            }
        }
        if matches!(
            record.outcome,
            Outcome::Profitable | Outcome::BelowMinProfit
        ) {
            // Gas for the route as it would land if its profit covered the minimum.
            let route = build_route(candidate, 1, deadline)?;
            let data = executeCall { route }.abi_encode();
            if let Ok(value) = self.call(&data, &block, "eth_estimateGas").await? {
                record.gas_estimate = Some(evm::parse_quantity(&value)?);
            }
        }
        Ok(())
    }

    async fn call(
        &self,
        data: &[u8],
        block: &str,
        method: &str,
    ) -> Result<std::result::Result<Value, Value>> {
        let params = json!([
            {"from": self.owner.to_string(), "to": EXECUTOR_ADDRESS, "data": format!("0x{}", evm::hex_encode(data))},
            block,
            {EXECUTOR_ADDRESS: {"code": format!("0x{}", evm::hex_encode(&self.runtime_code))}},
        ]);
        self.rpc.request_outcome(method, &params).await
    }
}

/// The `execute` argument for a candidate. At least one leg must be v4.
pub fn build_route(candidate: &RhExecCandidate, min_profit: u128, deadline: u64) -> Result<Route> {
    ensure!(
        matches!(candidate.buy, PoolRef::V4 { .. }) || matches!(candidate.sell, PoolRef::V4 { .. }),
        "v3↔v3 routes need inventory; the executor requires a v4 leg"
    );
    Ok(Route {
        quote: candidate.quote,
        token: candidate.token,
        tokenAmount: candidate.token_amount,
        buy: leg(&candidate.buy),
        sell: leg(&candidate.sell),
        minProfit: U256::from(min_profit),
        deadline: U256::from(deadline),
    })
}

fn leg(pool: &PoolRef) -> Leg {
    match pool {
        PoolRef::V4 { key, .. } => Leg {
            isV4: true,
            v3Pool: Address::ZERO,
            key: PoolKey {
                currency0: key.currency0,
                currency1: key.currency1,
                fee: key.fee,
                tickSpacing: key.tickSpacing,
                hooks: key.hooks,
            },
        },
        PoolRef::V3 { address, .. } => Leg {
            isV4: false,
            v3Pool: *address,
            key: PoolKey {
                currency0: Address::ZERO,
                currency1: Address::ZERO,
                fee: Default::default(),
                tickSpacing: Default::default(),
                hooks: Address::ZERO,
            },
        },
    }
}

/// Maps a JSON-RPC revert to an outcome, the profit it reports, and a message.
pub fn classify_revert(error: &Value) -> (Outcome, Option<u128>, Option<String>) {
    let data = error
        .get("data")
        .and_then(Value::as_str)
        .and_then(|hex| Bytes::from_str(hex).ok())
        .unwrap_or_default();
    if let Ok(decoded) = InsufficientProfit::abi_decode(&data) {
        let profit = u128::try_from(decoded.profit).ok();
        return (Outcome::BelowMinProfit, profit, None);
    }
    if Unprofitable::abi_decode(&data).is_ok() {
        return (Outcome::Unprofitable, None, None);
    }
    let named = [
        (NotOwner::SELECTOR, "NotOwner"),
        (NotPoolManager::SELECTOR, "NotPoolManager"),
        (UnexpectedCallback::SELECTOR, "UnexpectedCallback"),
        (Expired::SELECTOR, "Expired"),
        (UnsupportedRoute::SELECTOR, "UnsupportedRoute"),
        (TransferFailed::SELECTOR, "TransferFailed"),
    ]
    .into_iter()
    .find(|(selector, _)| data.get(..4) == Some(selector.as_slice()))
    .map(|(_, name)| name.to_owned());
    (
        Outcome::Failed,
        None,
        Some(named.unwrap_or_else(|| error.to_string())),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloy_primitives::{aliases::I24, aliases::U24, B256};

    fn address(byte: u8) -> Address {
        Address::repeat_byte(byte)
    }

    fn v4_pool() -> PoolRef {
        PoolRef::V4 {
            id: B256::repeat_byte(9),
            key: evm::v4::PoolKey {
                currency0: address(1),
                currency1: address(2),
                fee: U24::from(3_000),
                tickSpacing: I24::try_from(60).unwrap(),
                hooks: address(7),
            },
        }
    }

    fn v3_pool() -> PoolRef {
        PoolRef::V3 {
            address: address(5),
            fee: 500,
        }
    }

    fn candidate(buy: PoolRef, sell: PoolRef) -> RhExecCandidate {
        RhExecCandidate {
            route_key: "AAPL:a:b:1".to_owned(),
            symbol: "AAPL".to_owned(),
            buy_venue: "a".to_owned(),
            sell_venue: "b".to_owned(),
            token: address(2),
            quote: address(1),
            token_amount: U256::from(10_u64.pow(18)),
            buy,
            sell,
            quoted_gross: 1_234,
            block: 42,
        }
    }

    #[test]
    fn route_carries_pool_keys_amount_and_guards() {
        let route = build_route(&candidate(v4_pool(), v3_pool()), 50_000, 1_700_000_030).unwrap();
        assert!(route.buy.isV4 && !route.sell.isV4);
        assert_eq!(route.buy.key.fee, U24::from(3_000));
        assert_eq!(
            route.buy.key.hooks,
            address(7),
            "hooked pools keep their hook"
        );
        assert_eq!(route.sell.v3Pool, address(5));
        assert_eq!(
            route.sell.key.currency0,
            Address::ZERO,
            "v3 legs carry an empty key"
        );
        assert_eq!(route.tokenAmount, U256::from(10_u64.pow(18)));
        assert_eq!(route.minProfit, U256::from(50_000));
        assert_eq!(route.deadline, U256::from(1_700_000_030));

        // Same ABI as the contract: execute((address,address,uint256,(bool,address,(address,address,uint24,int24,address)),...))
        assert_eq!(
            executeCall::SELECTOR,
            [0xf3, 0xd5, 0x3e, 0xe5],
            "forge methodIdentifiers"
        );
    }

    #[test]
    fn v3_to_v3_routes_are_refused() {
        let error = build_route(&candidate(v3_pool(), v3_pool()), 1, 1).unwrap_err();
        assert!(error.to_string().contains("v4 leg"), "{error}");
    }

    #[test]
    fn reverts_map_to_outcomes_and_keep_the_reported_profit() {
        let revert = |data: Vec<u8>| json!({"code": 3, "message": "execution reverted", "data": format!("0x{}", evm::hex_encode(&data))});

        let below = InsufficientProfit {
            profit: U256::from(812),
            minProfit: U256::from(50_000),
        }
        .abi_encode();
        assert_eq!(
            classify_revert(&revert(below)),
            (Outcome::BelowMinProfit, Some(812), None)
        );
        // Live revert data from the AAPL v4↔v3 route (`0x0b4cb199`).
        assert_eq!(
            classify_revert(&revert(vec![0x0b, 0x4c, 0xb1, 0x99])),
            (Outcome::Unprofitable, None, None)
        );
        assert_eq!(
            classify_revert(&revert(Expired {}.abi_encode())),
            (Outcome::Failed, None, Some("Expired".to_owned()))
        );
        let (outcome, profit, message) =
            classify_revert(&json!({"code": -32000, "message": "header not found"}));
        assert_eq!((outcome, profit), (Outcome::Failed, None));
        assert!(message.unwrap().contains("header not found"));
    }

    #[test]
    fn embedded_creation_code_matches_the_forge_build() {
        let artifact = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/contracts/out/PoolArbExecutor.sol/PoolArbExecutor.json"
        );
        let Ok(text) = std::fs::read_to_string(artifact) else {
            eprintln!("no forge output at {artifact}; run `forge build` in contracts/ to check the embedded code");
            return;
        };
        let json: Value = serde_json::from_str(&text).unwrap();
        let built = json["bytecode"]["object"]
            .as_str()
            .unwrap()
            .trim_start_matches("0x");
        assert_eq!(
            CREATION_CODE.trim(),
            built,
            "re-export contracts/artifacts/PoolArbExecutor.creation.hex"
        );
    }

    #[test]
    fn questdb_row_records_quote_and_simulation_side_by_side() {
        let record = RhExecRecord {
            route_key: "AAPL:a:b:1".to_owned(),
            symbol: "AAPL".to_owned(),
            buy_venue: "a".to_owned(),
            sell_venue: "b".to_owned(),
            token_amount: "1000000000000000000".to_owned(),
            block: 42,
            outcome: Outcome::BelowMinProfit,
            quoted_gross: 1_234,
            simulated_profit: Some(1_230),
            min_profit: 50_000,
            gas_estimate: Some(210_000),
            calldata_bytes: 484,
            error: None,
        };
        let line = record.questdb_line(1).unwrap();
        assert!(
            line.starts_with(
                "rh_exec_dry_runs,symbol=AAPL,buy_venue=a,sell_venue=b,outcome=below_min_profit "
            ),
            "{line}"
        );
        for field in [
            "quoted_gross=1234i",
            "simulated_profit=1230i",
            "min_profit=50000i",
            "gas_estimate=210000i",
        ] {
            assert!(line.contains(field), "{field} missing from {line}");
        }
    }
}
