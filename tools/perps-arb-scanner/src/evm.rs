//! Minimal Robinhood Chain (EVM, chain 4663) client for size-aware Uniswap quotes.
//!
//! Every quote comes from Uniswap's own on-chain quoters (V4Quoter, QuoterV2), so
//! pool fees and v4 hook behaviour are simulated by the contracts, not re-derived
//! here. All quotes for one tick go through one `UniswapInterfaceMulticall` call,
//! which pins them to a single block and keeps the public RPC under its rate limit.

use alloy_primitives::{aliases::I24, aliases::U24, Address, Bytes, B256, U160, U256};
use alloy_sol_types::{sol, SolCall, SolEvent, SolValue};
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    str::FromStr,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
    time::Duration,
};
use tokio::{sync::Mutex, time::Instant};

/// Addresses from Uniswap's deployment pages for Robinhood Chain (4663):
/// developers.uniswap.org/docs/protocols/v4/deployments and .../v3-robinhood-chain-deployments.
pub const POOL_MANAGER: &str = "0x8366a39cc670b4001a1121b8f6a443a643e40951";
pub const STATE_VIEW: &str = "0xf3334192d15450cdd385c8b70e03f9a6bd9e673b";
pub const V4_QUOTER: &str = "0x8dc178efb8111bb0973dd9d722ebeff267c98f94";
pub const V3_FACTORY: &str = "0x1f7d7550b1b028f7571e69a784071f0205fd2efa";
pub const V3_QUOTER_V2: &str = "0x33e885ed0ec9bf04ecfb19341582aadcb4c8a9e7";
pub const MULTICALL: &str = "0x282a3c4d320cc7f0d5eaf56b8029e4b88338f0a3";
/// USDG, 6 decimals (docs.robinhood.com/chain/contracts).
pub const USDG: &str = "0x5fc5360d0400a0fd4f2af552add042d716f1d168";
pub const USDG_DECIMALS: u8 = 6;
/// Arbitrum's ArbSys precompile. In Nitro's EVM `block.number` is the *L1*
/// block, so the Multicall's `blockNumber` is not the L2 block that logs and
/// `newHeads` report; `arbBlockNumber()` is.
pub const ARB_SYS: &str = "0x0000000000000000000000000000000000000064";
/// The official RPC accepts `eth_getLogs` spans of at most 10,000,000 blocks.
const LOG_SPAN: u64 = 10_000_000;
const MIN_LOG_SPAN: u64 = 50_000;
const V3_FEE_TIERS: [u32; 4] = [100, 500, 3_000, 10_000];
const QUOTE_GAS_LIMIT: u64 = 1_500_000;
const MULTICALL_CHUNK: usize = 24;

pub mod v4 {
    alloy_sol_types::sol! {
        #[derive(Debug, PartialEq, Eq)]
        struct PoolKey {
            address currency0;
            address currency1;
            uint24 fee;
            int24 tickSpacing;
            address hooks;
        }
        struct QuoteExactSingleParams {
            PoolKey poolKey;
            bool zeroForOne;
            uint128 exactAmount;
            bytes hookData;
        }
        function quoteExactInputSingle(QuoteExactSingleParams params) external returns (uint256 amountOut, uint256 gasEstimate);
        function quoteExactOutputSingle(QuoteExactSingleParams params) external returns (uint256 amountIn, uint256 gasEstimate);
        function getSlot0(bytes32 poolId) external view returns (uint160 sqrtPriceX96, int24 tick, uint24 protocolFee, uint24 lpFee);
        function getLiquidity(bytes32 poolId) external view returns (uint128 liquidity);
        event Initialize(bytes32 indexed id, address indexed currency0, address indexed currency1, uint24 fee, int24 tickSpacing, address hooks, uint160 sqrtPriceX96, int24 tick);
    }
}

pub mod v3 {
    alloy_sol_types::sol! {
        struct QuoteExactInputSingleParams {
            address tokenIn;
            address tokenOut;
            uint256 amountIn;
            uint24 fee;
            uint160 sqrtPriceLimitX96;
        }
        struct QuoteExactOutputSingleParams {
            address tokenIn;
            address tokenOut;
            uint256 amount;
            uint24 fee;
            uint160 sqrtPriceLimitX96;
        }
        function quoteExactInputSingle(QuoteExactInputSingleParams params) external returns (uint256 amountOut, uint160 sqrtPriceX96After, uint32 initializedTicksCrossed, uint256 gasEstimate);
        function quoteExactOutputSingle(QuoteExactOutputSingleParams params) external returns (uint256 amountIn, uint160 sqrtPriceX96After, uint32 initializedTicksCrossed, uint256 gasEstimate);
        function getPool(address tokenA, address tokenB, uint24 fee) external view returns (address pool);
        function liquidity() external view returns (uint128);
        function slot0() external view returns (uint160 sqrtPriceX96, int24 tick, uint16 observationIndex, uint16 observationCardinality, uint16 observationCardinalityNext, uint8 feeProtocol, bool unlocked);
    }
}

sol! {
    struct MulticallCall {
        address target;
        uint256 gasLimit;
        bytes callData;
    }
    struct MulticallResult {
        bool success;
        uint256 gasUsed;
        bytes returnData;
    }
    function multicall(MulticallCall[] calls) external returns (uint256 blockNumber, MulticallResult[] returnData);
    function arbBlockNumber() external view returns (uint256);
}

/// A Uniswap pool that trades a stock token against USDG.
#[derive(Debug, Clone)]
pub enum PoolRef {
    V4 { id: B256, key: v4::PoolKey },
    V3 { address: Address, fee: u32 },
}

impl PoolRef {
    pub fn label(&self) -> String {
        match self {
            Self::V4 { id, key } => {
                let hook = if key.hooks == Address::ZERO {
                    ""
                } else {
                    "+hook"
                };
                format!("rh:v4:{}{}", short_hex(&id.to_string()), hook)
            }
            Self::V3 { address, fee } => {
                format!(
                    "rh:v3:{}:{}bp",
                    short_hex(&address.to_string()),
                    f64::from(*fee) / 100.0
                )
            }
        }
    }

    pub fn id(&self) -> String {
        match self {
            Self::V4 { id, .. } => id.to_string(),
            Self::V3 { address, .. } => address.to_string(),
        }
    }
}

pub fn short_hex(value: &str) -> String {
    if value.len() > 12 {
        format!("{}…{}", &value[..6], &value[value.len() - 4..])
    } else {
        value.to_owned()
    }
}

/// JSON-RPC over HTTP with a minimum spacing between requests and 429 backoff.
/// The public Robinhood Chain RPC rate-limits aggressively, so everything funnels
/// through one pacer per client.
#[derive(Clone)]
pub struct EvmRpc {
    http: reqwest::Client,
    url: String,
    next_id: Arc<AtomicU64>,
    pacer: Arc<Mutex<Instant>>,
    min_spacing: Duration,
}

impl EvmRpc {
    pub fn new(url: String, min_spacing: Duration) -> Result<Self> {
        Ok(Self {
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(20))
                .build()?,
            url,
            next_id: Arc::new(AtomicU64::new(1)),
            pacer: Arc::new(Mutex::new(Instant::now())),
            min_spacing,
        })
    }

    async fn pace(&self) {
        let mut next_allowed = self.pacer.lock().await;
        let now = Instant::now();
        if *next_allowed > now {
            tokio::time::sleep_until(*next_allowed).await;
        }
        *next_allowed = Instant::now() + self.min_spacing;
    }

    pub async fn request(&self, method: &str, params: Value) -> Result<Value> {
        match self.request_outcome(method, &params).await? {
            Ok(result) => Ok(result),
            Err(error) => bail!("{method} failed: {error}"),
        }
    }

    /// Like `request`, but a JSON-RPC error object (for example a revert with
    /// its `data`) comes back as `Ok(Err(error))` instead of a flattened message.
    pub async fn request_outcome(
        &self,
        method: &str,
        params: &Value,
    ) -> Result<std::result::Result<Value, Value>> {
        let mut backoff = Duration::from_millis(500);
        for attempt in 0..6 {
            self.pace().await;
            let id = self.next_id.fetch_add(1, Ordering::Relaxed);
            let response = self
                .http
                .post(&self.url)
                .json(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
                .send()
                .await
                .with_context(|| format!("{method} request"))?;
            let status = response.status();
            let body: Value = if status.as_u16() == 429 {
                json!({"error": {"code": 429, "message": "Too Many Requests"}})
            } else {
                response
                    .json()
                    .await
                    .with_context(|| format!("{method} response (HTTP {status})"))?
            };
            let rate_limited = body.pointer("/error/code").and_then(Value::as_i64) == Some(429);
            if rate_limited && attempt < 5 {
                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(Duration::from_secs(15));
                continue;
            }
            if let Some(error) = body.get("error") {
                return Ok(Err(error.clone()));
            }
            return body
                .get("result")
                .cloned()
                .map(Ok)
                .with_context(|| format!("{method} returned no result"));
        }
        bail!("{method} kept hitting the rate limit")
    }

    pub async fn block_number(&self) -> Result<u64> {
        let value = self.request("eth_blockNumber", json!([])).await?;
        parse_quantity(&value)
    }

    pub async fn call(&self, to: &str, data: &[u8]) -> Result<Bytes> {
        let value = self
            .request(
                "eth_call",
                json!([{"to": to, "data": format!("0x{}", hex_encode(data))}, "latest"]),
            )
            .await?;
        let text = value.as_str().context("eth_call result is not a string")?;
        Bytes::from_str(text).context("eth_call result is not hex")
    }

    /// Every v4 pool ever initialized for this currency pair, from `Initialize` logs.
    pub async fn discover_v4_pools(&self, token: Address, quote: Address) -> Result<Vec<PoolRef>> {
        let (currency0, currency1) = sort_pair(token, quote);
        let head = self.block_number().await?;
        let topic0 = format!("{:?}", v4::Initialize::SIGNATURE_HASH);
        let mut pools = Vec::new();
        // Ranges still to scan, newest last so it is scanned first.
        let mut ranges: Vec<(u64, u64)> = (0..=head / LOG_SPAN)
            .map(|chunk| (chunk * LOG_SPAN, head.min(chunk * LOG_SPAN + LOG_SPAN - 1)))
            .collect();
        while let Some((from, to)) = ranges.pop() {
            let result = self
                .request(
                    "eth_getLogs",
                    json!([{
                        "address": POOL_MANAGER,
                        "fromBlock": format!("0x{from:x}"),
                        "toBlock": format!("0x{to:x}"),
                        "topics": [topic0, null, address_topic(currency0), address_topic(currency1)],
                    }]),
                )
                .await;
            let logs = match result {
                Ok(logs) => logs,
                // Busy block ranges can time out server-side; halve until they fit.
                Err(error) if to - from >= MIN_LOG_SPAN && is_retryable_log_error(&error) => {
                    let mid = from + (to - from) / 2;
                    ranges.push((from, mid));
                    ranges.push((mid + 1, to));
                    continue;
                }
                Err(error) => return Err(error.context(format!("Initialize logs {from}..{to}"))),
            };
            for log in logs
                .as_array()
                .context("eth_getLogs result is not an array")?
            {
                pools.push(decode_initialize(log)?);
            }
        }
        Ok(pools)
    }

    /// Canonical Uniswap v3 pools for this pair at the standard fee tiers.
    pub async fn discover_v3_pools(&self, token: Address, quote: Address) -> Result<Vec<PoolRef>> {
        let factory = Address::from_str(V3_FACTORY)?;
        let calls: Vec<_> = V3_FEE_TIERS
            .iter()
            .map(|&fee| MulticallCall {
                target: factory,
                gasLimit: U256::from(QUOTE_GAS_LIMIT),
                callData: v3::getPoolCall {
                    tokenA: token,
                    tokenB: quote,
                    fee: U24::from(fee),
                }
                .abi_encode()
                .into(),
            })
            .collect();
        let (_, results) = self.multicall(calls).await?;
        let mut pools = Vec::new();
        for (fee, result) in V3_FEE_TIERS.iter().zip(results) {
            let Some(data) = result else { continue };
            let address = v3::getPoolCall::abi_decode_returns(&data)?;
            if address != Address::ZERO {
                pools.push(PoolRef::V3 { address, fee: *fee });
            }
        }
        Ok(pools)
    }

    /// In-range liquidity for each pool; used only to rank discovered pools.
    pub async fn liquidity(&self, pools: &[PoolRef]) -> Result<Vec<Option<u128>>> {
        let state_view = Address::from_str(STATE_VIEW)?;
        let calls = pools
            .iter()
            .map(|pool| match pool {
                PoolRef::V4 { id, .. } => MulticallCall {
                    target: state_view,
                    gasLimit: U256::from(QUOTE_GAS_LIMIT),
                    callData: v4::getLiquidityCall { poolId: *id }.abi_encode().into(),
                },
                PoolRef::V3 { address, .. } => MulticallCall {
                    target: *address,
                    gasLimit: U256::from(QUOTE_GAS_LIMIT),
                    callData: v3::liquidityCall {}.abi_encode().into(),
                },
            })
            .collect();
        let (_, results) = self.multicall(calls).await?;
        Ok(pools
            .iter()
            .zip(results)
            .map(|(pool, result)| {
                let data = result?;
                match pool {
                    PoolRef::V4 { .. } => v4::getLiquidityCall::abi_decode_returns(&data).ok(),
                    PoolRef::V3 { .. } => v3::liquidityCall::abi_decode_returns(&data).ok(),
                }
            })
            .collect())
    }

    /// Runs calls through UniswapInterfaceMulticall. Returns the L2 block number
    /// and, per call, `Some(returnData)` on success or `None` when that call reverted.
    pub async fn multicall(&self, calls: Vec<MulticallCall>) -> Result<(u64, Vec<Option<Bytes>>)> {
        let mut block = 0;
        let mut out = Vec::with_capacity(calls.len());
        let arb_block_call = MulticallCall {
            target: Address::from_str(ARB_SYS)?,
            gasLimit: U256::from(QUOTE_GAS_LIMIT),
            callData: arbBlockNumberCall {}.abi_encode().into(),
        };
        for chunk in calls.chunks(MULTICALL_CHUNK) {
            let mut batch = chunk.to_vec();
            batch.push(arb_block_call.clone());
            let data = multicallCall { calls: batch }.abi_encode();
            let raw = self.call(MULTICALL, &data).await?;
            let mut decoded = multicallCall::abi_decode_returns(&raw)?;
            ensure!(
                decoded.returnData.len() == chunk.len() + 1,
                "multicall returned {} results for {} calls",
                decoded.returnData.len(),
                chunk.len() + 1
            );
            let arb_block = decoded.returnData.pop().expect("length checked above");
            let chunk_block = l2_block(decoded.blockNumber, &arb_block);
            // Chunks of one tick may land on different blocks; report the oldest.
            block = if block == 0 {
                chunk_block
            } else {
                block.min(chunk_block)
            };
            out.extend(
                decoded
                    .returnData
                    .into_iter()
                    .map(|result| result.success.then_some(result.returnData)),
            );
        }
        Ok((block, out))
    }
}

/// A buy (exact output of `token_amount`) or sell (exact input) quote request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Side {
    /// Pay USDG, receive exactly `token_amount` stock tokens.
    Buy,
    /// Pay exactly `token_amount` stock tokens, receive USDG.
    Sell,
}

pub fn quote_call(
    pool: &PoolRef,
    token: Address,
    quote: Address,
    side: Side,
    token_amount: U256,
) -> Result<MulticallCall> {
    let call_data: Vec<u8> = match pool {
        PoolRef::V4 { key, .. } => {
            let token_is_0 = key.currency0 == token;
            ensure!(
                token_is_0 || key.currency1 == token,
                "pool key does not contain the stock token"
            );
            let exact_amount = u128::try_from(token_amount).context("amount exceeds uint128")?;
            let params = v4::QuoteExactSingleParams {
                poolKey: key.clone(),
                // Selling the token means token -> quote.
                zeroForOne: (side == Side::Sell) == token_is_0,
                exactAmount: exact_amount,
                hookData: Bytes::new(),
            };
            match side {
                Side::Sell => v4::quoteExactInputSingleCall { params }.abi_encode(),
                Side::Buy => v4::quoteExactOutputSingleCall { params }.abi_encode(),
            }
        }
        PoolRef::V3 { fee, .. } => match side {
            Side::Sell => v3::quoteExactInputSingleCall {
                params: v3::QuoteExactInputSingleParams {
                    tokenIn: token,
                    tokenOut: quote,
                    amountIn: token_amount,
                    fee: U24::from(*fee),
                    sqrtPriceLimitX96: U160::ZERO,
                },
            }
            .abi_encode(),
            Side::Buy => v3::quoteExactOutputSingleCall {
                params: v3::QuoteExactOutputSingleParams {
                    tokenIn: quote,
                    tokenOut: token,
                    amount: token_amount,
                    fee: U24::from(*fee),
                    sqrtPriceLimitX96: U160::ZERO,
                },
            }
            .abi_encode(),
        },
    };
    let target = match pool {
        PoolRef::V4 { .. } => V4_QUOTER,
        PoolRef::V3 { .. } => V3_QUOTER_V2,
    };
    Ok(MulticallCall {
        target: Address::from_str(target)?,
        gasLimit: U256::from(QUOTE_GAS_LIMIT),
        callData: call_data.into(),
    })
}

/// Decodes a quoter result into the USDG amount (paid for a buy, received for a sell).
pub fn decode_quote(pool: &PoolRef, side: Side, data: &[u8]) -> Result<U256> {
    Ok(match (pool, side) {
        (PoolRef::V4 { .. }, Side::Sell) => {
            v4::quoteExactInputSingleCall::abi_decode_returns(data)?.amountOut
        }
        (PoolRef::V4 { .. }, Side::Buy) => {
            v4::quoteExactOutputSingleCall::abi_decode_returns(data)?.amountIn
        }
        (PoolRef::V3 { .. }, Side::Sell) => {
            v3::quoteExactInputSingleCall::abi_decode_returns(data)?.amountOut
        }
        (PoolRef::V3 { .. }, Side::Buy) => {
            v3::quoteExactOutputSingleCall::abi_decode_returns(data)?.amountIn
        }
    })
}

/// The chunk's L2 block from its trailing `arbBlockNumber()` call, falling back
/// to the Multicall's `block.number` (the L1 block on Nitro) if ArbSys failed.
fn l2_block(multicall_block: U256, arb_block: &MulticallResult) -> u64 {
    let block = if arb_block.success {
        arbBlockNumberCall::abi_decode_returns(&arb_block.returnData).unwrap_or(multicall_block)
    } else {
        multicall_block
    };
    u64::try_from(block).unwrap_or(u64::MAX)
}

fn decode_initialize(log: &Value) -> Result<PoolRef> {
    let topics: Vec<B256> = log
        .get("topics")
        .and_then(Value::as_array)
        .context("log without topics")?
        .iter()
        .map(|topic| {
            B256::from_str(topic.as_str().unwrap_or_default()).context("topic is not bytes32")
        })
        .collect::<Result<_>>()?;
    ensure!(topics.len() == 4, "Initialize log must have 4 topics");
    let data = Bytes::from_str(log.get("data").and_then(Value::as_str).unwrap_or("0x"))?;
    let (fee, tick_spacing, hooks, _sqrt, _tick) =
        <(U24, I24, Address, U160, I24)>::abi_decode(&data).context("decoding Initialize data")?;
    let key = v4::PoolKey {
        currency0: Address::from_word(topics[2]),
        currency1: Address::from_word(topics[3]),
        fee,
        tickSpacing: tick_spacing,
        hooks,
    };
    let id = pool_id(&key);
    ensure!(
        id == topics[1],
        "Initialize log poolId does not match keccak(PoolKey)"
    );
    Ok(PoolRef::V4 { id, key })
}

/// `PoolId = keccak256(abi.encode(PoolKey))`.
pub fn pool_id(key: &v4::PoolKey) -> B256 {
    alloy_primitives::keccak256(key.abi_encode())
}

pub fn sort_pair(a: Address, b: Address) -> (Address, Address) {
    if a < b {
        (a, b)
    } else {
        (b, a)
    }
}

fn is_retryable_log_error(error: &anyhow::Error) -> bool {
    let text = format!("{error:#}").to_ascii_lowercase();
    [
        "timed out",
        "timeout",
        "too many results",
        "narrow the block range",
        "response size",
    ]
    .iter()
    .any(|needle| text.contains(needle))
}

fn address_topic(address: Address) -> String {
    format!("{:?}", address.into_word())
}

pub fn parse_quantity(value: &Value) -> Result<u64> {
    let text = value.as_str().context("quantity is not a string")?;
    u64::from_str_radix(text.trim_start_matches("0x"), 16).context("quantity is not hex")
}

pub fn hex_encode(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut out, byte| {
            let _ = write!(out, "{byte:02x}");
            out
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn addr(value: &str) -> Address {
        Address::from_str(value).unwrap()
    }

    /// AAPL/USDG 0.30% v4 pool on Robinhood Chain, observed from its Initialize log
    /// (block 8,379,983) on 2026-09-30.
    fn aapl_usdg_key() -> v4::PoolKey {
        v4::PoolKey {
            currency0: addr(USDG),
            currency1: addr("0xaF3D76f1834A1d425780943C99Ea8A608f8a93f9"),
            fee: U24::from(3_000),
            tickSpacing: I24::try_from(60).unwrap(),
            hooks: Address::ZERO,
        }
    }

    #[test]
    fn selectors_match_uniswap_abis() {
        // keccak256 of the canonical signatures, computed independently.
        assert_eq!(
            v4::quoteExactInputSingleCall::SELECTOR,
            [0xaa, 0x9d, 0x21, 0xcb]
        );
        assert_eq!(
            v4::quoteExactOutputSingleCall::SELECTOR,
            [0x58, 0x73, 0x30, 0x73]
        );
        assert_eq!(v4::getSlot0Call::SELECTOR, [0xc8, 0x15, 0x64, 0x1c]);
        assert_eq!(v4::getLiquidityCall::SELECTOR, [0xfa, 0x67, 0x93, 0xd5]);
        assert_eq!(
            format!("{:?}", v4::Initialize::SIGNATURE_HASH),
            "0xdd466e674ea557f56295e2d0218a125ea4b4f0f6f3307b95f85e6110838d6438"
        );
    }

    #[test]
    fn quote_block_is_the_l2_block_from_arbsys_not_the_l1_block_number() {
        // Observed 2026-09-30: Multicall blockNumber 26,091,805 (L1) while
        // ArbSys.arbBlockNumber() returned 76,696,xxx (L2, what logs report).
        assert_eq!(arbBlockNumberCall::SELECTOR, [0xa3, 0xb1, 0xb3, 0x1d]);
        let l1 = U256::from(26_091_805_u64);
        let arb = MulticallResult {
            success: true,
            gasUsed: U256::ZERO,
            returnData: U256::from(76_696_727_u64).abi_encode().into(),
        };
        assert_eq!(l2_block(l1, &arb), 76_696_727);
        let failed = MulticallResult {
            success: false,
            ..arb
        };
        assert_eq!(
            l2_block(l1, &failed),
            26_091_805,
            "fallback when ArbSys reverts"
        );
    }

    #[test]
    fn pool_id_matches_the_on_chain_initialize_topic() {
        assert_eq!(
            pool_id(&aapl_usdg_key()).to_string(),
            "0xc748f4671a867db48b552f6b7650bf3255e05f80f00e3f7aad1b17ccb7898fdb"
        );
    }

    #[test]
    fn selling_the_token_sets_zero_for_one_from_currency_order() {
        let key = aapl_usdg_key();
        let token = key.currency1;
        let pool = PoolRef::V4 {
            id: pool_id(&key),
            key,
        };
        for (side, expected) in [(Side::Sell, false), (Side::Buy, true)] {
            let call = quote_call(
                &pool,
                token,
                addr(USDG),
                side,
                U256::from(10).pow(U256::from(18)),
            )
            .unwrap();
            let params = match side {
                Side::Sell => {
                    v4::quoteExactInputSingleCall::abi_decode(&call.callData)
                        .unwrap()
                        .params
                }
                Side::Buy => {
                    v4::quoteExactOutputSingleCall::abi_decode(&call.callData)
                        .unwrap()
                        .params
                }
            };
            assert_eq!(
                params.zeroForOne, expected,
                "{side:?}: AAPL is currency1, USDG currency0"
            );
        }
    }

    #[test]
    fn decodes_an_initialize_log_and_rejects_a_forged_pool_id() {
        let key = aapl_usdg_key();
        let data = (
            key.fee,
            key.tickSpacing,
            key.hooks,
            U160::from(1_u8),
            I24::ZERO,
        )
            .abi_encode();
        let mut log = json!({
            "topics": [
                format!("{:?}", v4::Initialize::SIGNATURE_HASH),
                pool_id(&key).to_string(),
                address_topic(key.currency0),
                address_topic(key.currency1),
            ],
            "data": format!("0x{}", hex_encode(&data)),
        });
        let PoolRef::V4 { key: decoded, .. } = decode_initialize(&log).unwrap() else {
            panic!("expected a v4 pool");
        };
        assert_eq!(decoded, key);
        log["topics"][1] = json!(format!("{:?}", B256::ZERO));
        assert!(
            decode_initialize(&log).is_err(),
            "a poolId that is not keccak(key) must be rejected"
        );
    }
}
