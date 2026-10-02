//! Event-driven Robinhood Chain ingestion for the stock-token lane.
//!
//! Two independent sources feed one channel of [`IngestEvent`]s:
//!
//! - **Sequencer feed** (`feed_url`): the Nitro broadcast of every sequenced
//!   message. `sequenceNumber` equals the L2 block number on this chain. It
//!   carries transactions, not logs, so it says *that* a block happened, not
//!   *which pools* it touched. It usually arrives before public RPC nodes have
//!   executed the block, which makes it the clock for "feed lead" metrics.
//! - **Node WebSocket** (`node_ws_url`): `eth_subscribe newHeads` (when the node
//!   has the block) and `eth_subscribe logs` filtered to the tracked pools:
//!   PoolManager `Swap`/`ModifyLiquidity` with topic1 = our v4 pool ids, and our
//!   v3 pool addresses with `Swap`/`Mint`/`Burn`. Each matching log becomes a
//!   [`PoolTouched`] that marks that pool dirty for a re-quote.
//!
//! The stock lane owns a [`RequoteScheduler`] (pure, deterministic) and an
//! [`IngestMonitor`] (metrics, QuestDB lines, WAL records, radar health).
//! Every source reconnects with backoff; the feed honours `Retry-After` because
//! the feed's edge blocks an IP for an hour after sustained rejected handshakes.

use crate::{
    evm::{PoolRef, POOL_MANAGER},
    questdb::{self, Field},
    radar::Radar,
    wal::{EventBody, Sequencer},
    ws_client::{self, HandshakeRejected, Incoming},
};
use alloy_primitives::{Address, B256, I256, U256};
use alloy_sol_types::SolEvent;
use anyhow::{bail, Context, Result};
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    str::FromStr,
    time::{Duration, Instant},
};
use tokio::sync::{mpsc, watch};
use tokio_tungstenite::tungstenite::Message;

pub const FEED_SOURCE: &str = "rh_feed";
pub const NODE_SOURCE: &str = "rh_node";
pub const NODE_HEAD_SOURCE: &str = "rh_node_head";
pub const DEFAULT_FEED_URL: &str = "wss://feed.mainnet.chain.robinhood.com";
/// Verified 2026-09-30: `eth_subscribe` newHeads and filtered logs both work here.
pub const DEFAULT_NODE_WS_URL: &str = "wss://robinhood-rpc.publicnode.com";

/// A source that goes quiet this long is treated as dead and reconnected.
/// Blocks arrive every ~100 ms and Nitro produces blocks only when there are
/// transactions, so this is generous; the feed also sends pings.
const STALL_TIMEOUT: Duration = Duration::from_secs(30);
/// A feed block whose header timestamp is this much older than its receipt is
/// backlog/catch-up, not live: it is kept but excluded from lead statistics.
const CATCH_UP_AFTER: Duration = Duration::from_secs(10);
/// Blocks kept waiting for their other half (feed or node) before being written alone.
const CLOCK_HORIZON_BLOCKS: u64 = 600;
const LAG_SAMPLES: usize = 20_000;
/// Re-quotes whose block is still older than the event's block are retried this many times.
const MAX_REQUOTE_RETRIES: u8 = 3;

pub mod v4_events {
    alloy_sol_types::sol! {
        event Swap(bytes32 indexed id, address indexed sender, int128 amount0, int128 amount1, uint160 sqrtPriceX96, uint128 liquidity, int24 tick, uint24 fee);
        event ModifyLiquidity(bytes32 indexed id, address indexed sender, int24 tickLower, int24 tickUpper, int256 liquidityDelta, bytes32 salt);
    }
}

pub mod v3_events {
    alloy_sol_types::sol! {
        event Swap(address indexed sender, address indexed recipient, int256 amount0, int256 amount1, uint160 sqrtPriceX96, uint128 liquidity, int24 tick);
        event Mint(address sender, address indexed owner, int24 indexed tickLower, int24 indexed tickUpper, uint128 amount, uint256 amount0, uint256 amount1);
        event Burn(address indexed owner, int24 indexed tickLower, int24 indexed tickUpper, uint128 amount, uint256 amount0, uint256 amount1);
    }
}

// ---------------------------------------------------------------------------
// Configuration

/// `[stocks.ingest]`. Every key is optional.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct IngestConfig {
    /// Nitro sequencer feed. Empty disables it. An own node's feed relay
    /// (e.g. `ws://127.0.0.1:9642`) is a drop-in replacement.
    pub feed_url: String,
    /// JSON-RPC WebSocket used for `eth_subscribe`. Defaults to publicnode
    /// (`ROBINHOOD_WS_URL` overrides). Set to `""` to disable: the lane then
    /// falls back to fixed polling every `stocks.scan_interval_ms`.
    pub node_ws_url: Option<String>,
    /// Minimum spacing between two re-quotes of any kind.
    pub debounce_ms: u64,
    /// Safety-net full re-quote while the node subscription is live.
    pub full_refresh_ms: u64,
    /// Without a live node WS, run a full re-quote after this many feed blocks
    /// (still no closer than `debounce_ms`). 0 disables feed-triggered re-quotes.
    ///
    /// Trade-off: the feed carries transactions, not logs, so a feed block only
    /// says the chain moved, not that one of our pools did. Re-quoting every
    /// block (~10/s) would spend every RPC call on unchanged pools and hit the
    /// public RPC's rate limit; re-quoting every N blocks bounds staleness to
    /// ~N × 100 ms at the cost of one full multicall + perp books per trigger.
    pub feed_trigger_every_blocks: u64,
}

impl Default for IngestConfig {
    fn default() -> Self {
        Self {
            feed_url: DEFAULT_FEED_URL.to_owned(),
            node_ws_url: Some(
                std::env::var("ROBINHOOD_WS_URL")
                    .ok()
                    .filter(|url| !url.trim().is_empty())
                    .unwrap_or_else(|| DEFAULT_NODE_WS_URL.to_owned()),
            ),
            debounce_ms: 150,
            full_refresh_ms: 60_000,
            feed_trigger_every_blocks: 50,
        }
    }
}

impl IngestConfig {
    pub fn node_ws_url(&self) -> Option<&str> {
        self.node_ws_url
            .as_deref()
            .map(str::trim)
            .filter(|url| !url.is_empty())
    }

    pub fn feed_url(&self) -> Option<&str> {
        Some(self.feed_url.trim()).filter(|url| !url.is_empty())
    }

    pub fn validate(&self) -> Result<()> {
        for url in self.feed_url().into_iter().chain(self.node_ws_url()) {
            ws_client::parse_url(url).with_context(|| format!("stocks.ingest URL {url}"))?;
        }
        anyhow::ensure!(
            self.full_refresh_ms >= 1_000,
            "stocks.ingest.full_refresh_ms must be at least 1000"
        );
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Events

/// A pool we quote, as the chain identifies it in logs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum TrackedPool {
    V4(B256),
    V3(Address),
}

impl TrackedPool {
    pub fn from_ref(pool: &PoolRef) -> Self {
        match pool {
            PoolRef::V4 { id, .. } => Self::V4(*id),
            PoolRef::V3 { address, .. } => Self::V3(*address),
        }
    }

    pub fn id(&self) -> String {
        match self {
            Self::V4(id) => id.to_string(),
            Self::V3(address) => address.to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct BlockSeen {
    pub number: u64,
    pub feed_recv_ns: u64,
    pub l1_block: Option<u64>,
    pub header_ts: Option<u64>,
    pub kind: u64,
    pub block_hash: Option<B256>,
    pub l2_msg_bytes: usize,
}

/// `L1MessageType_L2Message`: a sequencer-ordered transaction batch. Its header
/// timestamp is the sequencer's clock. Delayed-inbox kinds (9 = L1 deposit,
/// 13 = batch-posting report, ...) carry the older L1 timestamp even when the
/// block is live, so they never count as catch-up.
const KIND_L2_MESSAGE: u64 = 3;

impl BlockSeen {
    pub fn catch_up(&self) -> bool {
        self.kind == KIND_L2_MESSAGE
            && self.header_ts.is_some_and(|ts| {
                self.feed_recv_ns
                    .saturating_sub(ts.saturating_mul(1_000_000_000))
                    > CATCH_UP_AFTER.as_nanos() as u64
            })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct HeadSeen {
    pub number: u64,
    pub hash: B256,
    pub timestamp: u64,
    pub node_recv_ns: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PoolEventKind {
    Swap,
    ModifyLiquidity,
    Mint,
    Burn,
}

impl PoolEventKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Swap => "swap",
            Self::ModifyLiquidity => "modify_liquidity",
            Self::Mint => "mint",
            Self::Burn => "burn",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PoolTouched {
    pub pool: TrackedPool,
    pub block: u64,
    pub log_index: u64,
    pub kind: PoolEventKind,
    /// The log was reorged out (`removed: true`): the pool's state changed back.
    pub removed: bool,
    pub block_hash: B256,
    pub tx_hash: Option<B256>,
    pub recv_ns: u64,
    /// v4 `ModifyLiquidity`: `liquidityDelta` (int256, saturated to i128). Feeds
    /// [`crate::pool_health`]. `None` for other kinds and for v3 logs.
    pub liquidity_delta: Option<i128>,
    /// v4 `Swap`: the pool's in-range liquidity after the swap. `None` otherwise.
    pub liquidity_after: Option<u128>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum IngestEvent {
    FeedBlock(BlockSeen),
    /// Sequence numbers `from..=to` were never received.
    FeedGap {
        from: u64,
        to: u64,
    },
    FeedConfirmed(u64),
    FeedStatus {
        connected: bool,
        detail: String,
    },
    NodeHead(HeadSeen),
    Pool(PoolTouched),
    /// `connected` is true once newHeads and every log filter are subscribed.
    NodeStatus {
        connected: bool,
        detail: String,
    },
}

// ---------------------------------------------------------------------------
// Sequencer feed parsing

#[derive(Deserialize)]
struct BroadcastMessage {
    #[serde(default)]
    messages: Vec<FeedMessage>,
    #[serde(rename = "confirmedSequenceNumberMessage")]
    confirmed: Option<ConfirmedMessage>,
}

#[derive(Deserialize)]
struct ConfirmedMessage {
    #[serde(rename = "sequenceNumber")]
    sequence_number: u64,
}

#[derive(Deserialize)]
struct FeedMessage {
    #[serde(rename = "sequenceNumber")]
    sequence_number: u64,
    message: MessageWithMetadata,
    #[serde(rename = "blockHash")]
    block_hash: Option<String>,
}

#[derive(Deserialize)]
struct MessageWithMetadata {
    message: L1IncomingMessage,
}

#[derive(Deserialize)]
struct L1IncomingMessage {
    header: MessageHeader,
    #[serde(rename = "l2Msg", default)]
    l2_msg: String,
}

#[derive(Deserialize)]
struct MessageHeader {
    kind: u64,
    #[serde(rename = "blockNumber")]
    block_number: Option<u64>,
    timestamp: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct FeedFrame {
    pub blocks: Vec<BlockSeen>,
    pub confirmed: Option<u64>,
}

fn base64_decoded_len(text: &str) -> usize {
    let padding = text.bytes().rev().take_while(|&b| b == b'=').count();
    (text.len() / 4 * 3).saturating_sub(padding)
}

/// One broadcast frame: zero or more sequenced messages and/or a confirmation.
pub fn parse_feed_frame(text: &str, recv_ns: u64) -> Result<FeedFrame> {
    let frame: BroadcastMessage = serde_json::from_str(text).context("feed frame JSON")?;
    let blocks = frame
        .messages
        .into_iter()
        .map(|message| {
            let inner = message.message.message;
            Ok(BlockSeen {
                number: message.sequence_number,
                feed_recv_ns: recv_ns,
                l1_block: inner.header.block_number,
                header_ts: inner.header.timestamp,
                kind: inner.header.kind,
                block_hash: message
                    .block_hash
                    .as_deref()
                    .map(B256::from_str)
                    .transpose()
                    .context("feed blockHash")?,
                l2_msg_bytes: base64_decoded_len(&inner.l2_msg),
            })
        })
        .collect::<Result<_>>()?;
    Ok(FeedFrame {
        blocks,
        confirmed: frame.confirmed.map(|c| c.sequence_number),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeqCheck {
    First,
    Next,
    /// `from..=to` were skipped; the new number is accepted.
    Gap {
        from: u64,
        to: u64,
    },
    /// Already seen (a reconnect backlog overlapping what we had).
    Stale,
}

#[derive(Debug, Default, Clone)]
pub struct SeqTracker {
    last: Option<u64>,
}

impl SeqTracker {
    pub fn observe(&mut self, seq: u64) -> SeqCheck {
        let check = match self.last {
            None => SeqCheck::First,
            Some(last) if seq <= last => return SeqCheck::Stale,
            Some(last) if seq == last + 1 => SeqCheck::Next,
            Some(last) => SeqCheck::Gap {
                from: last + 1,
                to: seq - 1,
            },
        };
        self.last = Some(seq);
        check
    }

    pub fn next_expected(&self) -> Option<u64> {
        self.last.map(|last| last + 1)
    }
}

// ---------------------------------------------------------------------------
// Node WebSocket parsing

#[derive(Debug, Clone, PartialEq)]
pub enum NodeMessage {
    Ack { id: u64, result: Value },
    Failed { id: u64, error: Value },
    Notification { subscription: String, result: Value },
    Other,
}

pub fn parse_node_message(text: &str) -> Result<NodeMessage> {
    let value: Value = serde_json::from_str(text).context("node WS JSON")?;
    if value.get("method").and_then(Value::as_str) == Some("eth_subscription") {
        let params = value.get("params").context("notification without params")?;
        return Ok(NodeMessage::Notification {
            subscription: params
                .get("subscription")
                .and_then(Value::as_str)
                .context("notification without subscription id")?
                .to_owned(),
            result: params.get("result").cloned().unwrap_or(Value::Null),
        });
    }
    let Some(id) = value.get("id").and_then(Value::as_u64) else {
        return Ok(NodeMessage::Other);
    };
    Ok(match value.get("error") {
        Some(error) => NodeMessage::Failed {
            id,
            error: error.clone(),
        },
        None => NodeMessage::Ack {
            id,
            result: value.get("result").cloned().unwrap_or(Value::Null),
        },
    })
}

fn hex_u64(value: Option<&Value>) -> Result<u64> {
    let text = value
        .and_then(Value::as_str)
        .context("missing hex quantity")?;
    u64::from_str_radix(text.trim_start_matches("0x"), 16).context("bad hex quantity")
}

fn b256(value: Option<&Value>) -> Result<B256> {
    B256::from_str(value.and_then(Value::as_str).context("missing bytes32")?).context("bad bytes32")
}

pub fn parse_head(result: &Value, recv_ns: u64) -> Result<HeadSeen> {
    Ok(HeadSeen {
        number: hex_u64(result.get("number"))?,
        hash: b256(result.get("hash"))?,
        timestamp: hex_u64(result.get("timestamp")).unwrap_or_default(),
        node_recv_ns: recv_ns,
    })
}

/// Maps a log to the pool it touched, or `None` for logs we do not track.
pub fn classify_log(log: &Value, recv_ns: u64) -> Result<Option<PoolTouched>> {
    let address = Address::from_str(
        log.get("address")
            .and_then(Value::as_str)
            .context("log without address")?,
    )?;
    let topics: Vec<B256> = log
        .get("topics")
        .and_then(Value::as_array)
        .context("log without topics")?
        .iter()
        .map(|topic| b256(Some(topic)))
        .collect::<Result<_>>()?;
    let Some(&topic0) = topics.first() else {
        return Ok(None);
    };
    let pool_manager = Address::from_str(POOL_MANAGER)?;
    let (pool, kind) = if address == pool_manager {
        let kind = if topic0 == v4_events::Swap::SIGNATURE_HASH {
            PoolEventKind::Swap
        } else if topic0 == v4_events::ModifyLiquidity::SIGNATURE_HASH {
            PoolEventKind::ModifyLiquidity
        } else {
            return Ok(None);
        };
        let Some(&id) = topics.get(1) else {
            bail!("v4 {} log without a pool id topic", kind.as_str());
        };
        (TrackedPool::V4(id), kind)
    } else {
        let kind = if topic0 == v3_events::Swap::SIGNATURE_HASH {
            PoolEventKind::Swap
        } else if topic0 == v3_events::Mint::SIGNATURE_HASH {
            PoolEventKind::Mint
        } else if topic0 == v3_events::Burn::SIGNATURE_HASH {
            PoolEventKind::Burn
        } else {
            return Ok(None);
        };
        (TrackedPool::V3(address), kind)
    };
    let (liquidity_delta, liquidity_after) = match pool {
        TrackedPool::V4(_) => v4_liquidity_fields(kind, log.get("data").and_then(Value::as_str)),
        TrackedPool::V3(_) => (None, None),
    };
    Ok(Some(PoolTouched {
        pool,
        block: hex_u64(log.get("blockNumber"))?,
        log_index: hex_u64(log.get("logIndex"))?,
        kind,
        removed: log.get("removed").and_then(Value::as_bool).unwrap_or(false),
        block_hash: b256(log.get("blockHash"))?,
        tx_hash: log
            .get("transactionHash")
            .and_then(Value::as_str)
            .and_then(|hash| B256::from_str(hash).ok()),
        recv_ns,
        liquidity_delta,
        liquidity_after,
    }))
}

/// Liquidity numbers carried by a v4 log's data words:
/// `Swap(int128 amount0, int128 amount1, uint160 sqrtPriceX96, uint128 liquidity, int24, uint24)`
/// and `ModifyLiquidity(int24 tickLower, int24 tickUpper, int256 liquidityDelta, bytes32 salt)`.
/// Malformed or short data yields `None` rather than an error: these fields are advisory.
fn v4_liquidity_fields(kind: PoolEventKind, data: Option<&str>) -> (Option<i128>, Option<u128>) {
    let word = |i: usize| -> Option<U256> {
        let hex = data?.strip_prefix("0x")?;
        U256::from_str_radix(hex.get(64 * i..64 * (i + 1))?, 16).ok()
    };
    match kind {
        PoolEventKind::ModifyLiquidity => (word(2).map(saturating_i128), None),
        PoolEventKind::Swap => (None, word(3).map(|w| w.saturating_to::<u128>())),
        _ => (None, None),
    }
}

/// Two's-complement int256 word, saturated into i128.
fn saturating_i128(word: U256) -> i128 {
    let value = I256::from_raw(word);
    i128::try_from(value).unwrap_or(if value.is_negative() {
        i128::MIN
    } else {
        i128::MAX
    })
}

/// `eth_subscribe logs` filters for the tracked set: at most one v4 and one v3 filter.
pub fn log_filters(pools: &[TrackedPool]) -> Vec<Value> {
    let v4: Vec<String> = pools
        .iter()
        .filter_map(|pool| match pool {
            TrackedPool::V4(id) => Some(id.to_string()),
            TrackedPool::V3(_) => None,
        })
        .collect();
    let v3: Vec<String> = pools
        .iter()
        .filter_map(|pool| match pool {
            TrackedPool::V3(address) => Some(format!("{address:#x}")),
            TrackedPool::V4(_) => None,
        })
        .collect();
    let mut filters = Vec::new();
    if !v4.is_empty() {
        filters.push(json!({
            "address": POOL_MANAGER,
            "topics": [
                [v4_events::Swap::SIGNATURE_HASH.to_string(), v4_events::ModifyLiquidity::SIGNATURE_HASH.to_string()],
                v4,
            ],
        }));
    }
    if !v3.is_empty() {
        filters.push(json!({
            "address": v3,
            "topics": [[
                v3_events::Swap::SIGNATURE_HASH.to_string(),
                v3_events::Mint::SIGNATURE_HASH.to_string(),
                v3_events::Burn::SIGNATURE_HASH.to_string(),
            ]],
        }));
    }
    filters
}

/// Drops logs delivered twice (overlapping subscriptions, reconnects). The key
/// includes `removed`, so a reorg's removal notice is never mistaken for a
/// duplicate of the original log.
pub struct LogDeduper {
    seen: HashSet<(B256, u64, bool)>,
    order: VecDeque<(B256, u64, bool)>,
    capacity: usize,
}

impl LogDeduper {
    pub fn new(capacity: usize) -> Self {
        Self {
            seen: HashSet::new(),
            order: VecDeque::new(),
            capacity: capacity.max(1),
        }
    }

    /// True the first time a log is seen.
    pub fn first_sighting(&mut self, touched: &PoolTouched) -> bool {
        let key = (touched.block_hash, touched.log_index, touched.removed);
        if !self.seen.insert(key) {
            return false;
        }
        self.order.push_back(key);
        if self.order.len() > self.capacity {
            if let Some(old) = self.order.pop_front() {
                self.seen.remove(&old);
            }
        }
        true
    }
}

// ---------------------------------------------------------------------------
// Re-quote scheduling (pure; the lane passes `now`)

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FullReason {
    Startup,
    /// Periodic safety net while the node is live.
    Safety,
    /// Fixed polling: no live node subscription.
    Poll,
    /// Every N feed blocks without a live node subscription.
    Feed,
    /// The node (re)subscribed: logs may have been missed while it was down.
    Resubscribed,
    /// The previous full re-quote failed.
    Retry,
}

impl FullReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Startup => "startup",
            Self::Safety => "safety",
            Self::Poll => "poll",
            Self::Feed => "feed",
            Self::Resubscribed => "resubscribed",
            Self::Retry => "retry",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DirtyMark {
    block: u64,
    retries: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Requote {
    /// `None` for an event-driven re-quote of `pools` only.
    pub full: Option<FullReason>,
    /// Dirty pools this re-quote consumes, with the newest block that touched each.
    pub pools: Vec<(TrackedPool, u64)>,
    retries: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkOutcome {
    Dirty,
    /// Our last quote of this pool was already at or after the event's block.
    AlreadyFresh,
}

#[derive(Debug)]
pub struct RequoteScheduler {
    debounce: Duration,
    full_every_live: Duration,
    poll_every: Duration,
    feed_every_blocks: u64,
    failure_cooldown: Duration,
    dirty: HashMap<TrackedPool, DirtyMark>,
    quoted_block: HashMap<TrackedPool, u64>,
    full_block: u64,
    last_requote: Option<Instant>,
    last_full: Option<Instant>,
    cooldown_until: Option<Instant>,
    node_live: bool,
    feed_blocks: u64,
    full_requested: Option<FullReason>,
}

impl RequoteScheduler {
    pub fn new(
        debounce: Duration,
        full_every_live: Duration,
        poll_every: Duration,
        feed_every_blocks: u64,
    ) -> Self {
        Self {
            debounce,
            full_every_live,
            poll_every,
            feed_every_blocks,
            failure_cooldown: Duration::from_secs(1),
            dirty: HashMap::new(),
            quoted_block: HashMap::new(),
            full_block: 0,
            last_requote: None,
            last_full: None,
            cooldown_until: None,
            node_live: false,
            feed_blocks: 0,
            full_requested: Some(FullReason::Startup),
        }
    }

    #[cfg(test)]
    pub fn dirty_len(&self) -> usize {
        self.dirty.len()
    }

    fn quoted_at(&self, pool: &TrackedPool) -> u64 {
        self.quoted_block
            .get(pool)
            .copied()
            .unwrap_or(0)
            .max(self.full_block)
    }

    pub fn mark(&mut self, touched: &PoolTouched) -> MarkOutcome {
        // A removed log means the block we may have quoted was orphaned: the
        // quote at that height is from the wrong chain, so always re-quote.
        if !touched.removed && touched.block <= self.quoted_at(&touched.pool) {
            return MarkOutcome::AlreadyFresh;
        }
        let entry = self.dirty.entry(touched.pool).or_insert(DirtyMark {
            block: 0,
            retries: 0,
        });
        entry.block = entry.block.max(touched.block);
        MarkOutcome::Dirty
    }

    /// Holds every re-quote until `until` (e.g. pool discovery failed).
    pub fn defer(&mut self, until: Instant) {
        self.cooldown_until = Some(self.cooldown_until.map_or(until, |at| at.max(until)));
    }

    pub fn feed_block(&mut self) {
        self.feed_blocks += 1;
    }

    pub fn set_node_live(&mut self, live: bool) {
        if live && !self.node_live {
            self.full_requested.get_or_insert(FullReason::Resubscribed);
        }
        self.node_live = live;
    }

    fn full_interval(&self) -> Duration {
        if self.node_live {
            self.full_every_live
        } else {
            self.poll_every
        }
    }

    fn feed_trigger_reached(&self) -> bool {
        !self.node_live && self.feed_every_blocks > 0 && self.feed_blocks >= self.feed_every_blocks
    }

    fn earliest_allowed(&self, now: Instant) -> Instant {
        let mut at = now;
        if let Some(last) = self.last_requote {
            at = at.max(last + self.debounce);
        }
        if let Some(until) = self.cooldown_until {
            at = at.max(until);
        }
        at
    }

    fn full_reason(&self, now: Instant) -> Option<FullReason> {
        if let Some(reason) = self.full_requested {
            return Some(reason);
        }
        let Some(last_full) = self.last_full else {
            return Some(FullReason::Startup);
        };
        if now >= last_full + self.full_interval() {
            return Some(if self.node_live {
                FullReason::Safety
            } else {
                FullReason::Poll
            });
        }
        self.feed_trigger_reached().then_some(FullReason::Feed)
    }

    /// The next re-quote to run now, if any.
    pub fn due(&mut self, now: Instant) -> Option<Requote> {
        if now < self.earliest_allowed(now) {
            return None;
        }
        let full = self.full_reason(now);
        if full.is_none() && self.dirty.is_empty() {
            return None;
        }
        let mut drained: Vec<_> = self.dirty.drain().collect();
        drained.sort_by_key(|(pool, _)| *pool);
        self.last_requote = Some(now);
        if full.is_some() {
            self.last_full = Some(now);
            self.feed_blocks = 0;
            self.full_requested = None;
        }
        Some(Requote {
            full,
            pools: drained
                .iter()
                .map(|(pool, mark)| (*pool, mark.block))
                .collect(),
            retries: drained.iter().map(|(_, mark)| mark.retries).collect(),
        })
    }

    /// Records the outcome. `quoted_block` is the block the quotes were pinned
    /// to (`None` when the re-quote failed). Pools whose triggering event is
    /// newer than that block stay dirty (the quoting RPC lagged the WS node).
    /// Returns how many pools were re-marked.
    pub fn completed(
        &mut self,
        requote: &Requote,
        quoted_pools: &[TrackedPool],
        quoted_block: Option<u64>,
        now: Instant,
    ) -> usize {
        let Some(block) = quoted_block else {
            self.cooldown_until = Some(now + self.failure_cooldown);
            if requote.full.is_some() {
                self.full_requested.get_or_insert(FullReason::Retry);
            }
            return self.remark(requote, 0);
        };
        if requote.full.is_some() {
            self.full_block = self.full_block.max(block);
        }
        for pool in quoted_pools {
            let entry = self.quoted_block.entry(*pool).or_insert(0);
            *entry = (*entry).max(block);
        }
        self.remark(requote, block)
    }

    fn remark(&mut self, requote: &Requote, quoted_block: u64) -> usize {
        let mut remarked = 0;
        for (&(pool, block), &retries) in requote.pools.iter().zip(&requote.retries) {
            if block > quoted_block && retries < MAX_REQUOTE_RETRIES {
                let entry = self.dirty.entry(pool).or_insert(DirtyMark {
                    block,
                    retries: retries + 1,
                });
                entry.block = entry.block.max(block);
                remarked += 1;
            }
        }
        remarked
    }

    /// When the lane should next call [`Self::due`].
    pub fn next_wakeup(&self, now: Instant) -> Instant {
        let allowed = self.earliest_allowed(now);
        if self.full_requested.is_some()
            || self.last_full.is_none()
            || !self.dirty.is_empty()
            || self.feed_trigger_reached()
        {
            return allowed;
        }
        let next_full = self.last_full.expect("checked above") + self.full_interval();
        allowed.max(next_full)
    }
}

// ---------------------------------------------------------------------------
// Feed-vs-node block timing

#[derive(Debug, Clone, PartialEq)]
pub struct BlockTiming {
    pub block: u64,
    pub feed_recv_ns: Option<u64>,
    pub node_recv_ns: Option<u64>,
    pub catch_up: bool,
    /// Feed and node block hashes agree (None when either side is missing).
    pub hash_match: Option<bool>,
}

impl BlockTiming {
    /// Positive when the feed delivered the block before the node announced it.
    pub fn lead_ms(&self) -> Option<f64> {
        Some((self.node_recv_ns? as f64 - self.feed_recv_ns? as f64) / 1e6)
    }
}

#[derive(Debug, Default, Clone)]
struct ClockEntry {
    feed: Option<(u64, Option<B256>, bool)>,
    node: Option<(u64, B256)>,
}

/// Pairs each block's feed receipt with its node `newHeads` receipt.
#[derive(Debug, Default)]
pub struct BlockClock {
    pending: BTreeMap<u64, ClockEntry>,
    newest: u64,
}

impl BlockClock {
    pub fn feed(&mut self, block: &BlockSeen) -> Vec<BlockTiming> {
        let entry = self.pending.entry(block.number).or_default();
        entry
            .feed
            .get_or_insert((block.feed_recv_ns, block.block_hash, block.catch_up()));
        self.settle(block.number)
    }

    pub fn node(&mut self, head: &HeadSeen) -> Vec<BlockTiming> {
        let entry = self.pending.entry(head.number).or_default();
        entry.node.get_or_insert((head.node_recv_ns, head.hash));
        self.settle(head.number)
    }

    fn timing(block: u64, entry: &ClockEntry) -> BlockTiming {
        BlockTiming {
            block,
            feed_recv_ns: entry.feed.map(|(ns, _, _)| ns),
            node_recv_ns: entry.node.map(|(ns, _)| ns),
            catch_up: entry.feed.is_some_and(|(_, _, catch_up)| catch_up),
            hash_match: match (entry.feed, entry.node) {
                (Some((_, Some(feed), _)), Some((_, node))) => Some(feed == node),
                _ => None,
            },
        }
    }

    fn settle(&mut self, block: u64) -> Vec<BlockTiming> {
        let mut out = Vec::new();
        if let Some(entry) = self.pending.get(&block) {
            if entry.feed.is_some() && entry.node.is_some() {
                out.push(Self::timing(block, entry));
                self.pending.remove(&block);
            }
        }
        self.newest = self.newest.max(block);
        let horizon = self.newest.saturating_sub(CLOCK_HORIZON_BLOCKS);
        while let Some((&oldest, _)) = self.pending.first_key_value() {
            if oldest >= horizon {
                break;
            }
            let entry = self.pending.remove(&oldest).expect("key exists");
            out.push(Self::timing(oldest, &entry));
        }
        out
    }
}

// ---------------------------------------------------------------------------
// Metrics, health, QuestDB lines and WAL records

#[derive(Debug, Default, Clone)]
struct LinkState {
    connected: bool,
    detail: String,
    last_block: u64,
    blocks: u64,
    first_block_at: Option<Instant>,
}

impl LinkState {
    fn rate(&self) -> f64 {
        match self.first_block_at {
            Some(at) if at.elapsed() >= Duration::from_secs(1) => {
                self.blocks as f64 / at.elapsed().as_secs_f64()
            }
            _ => 0.0,
        }
    }
}

#[derive(Debug, Default, Clone)]
pub struct RequoteCounters {
    pub event: u64,
    pub full: BTreeMap<&'static str, u64>,
    pub failed: u64,
    pub already_fresh: u64,
    pub remarked: u64,
    pub untracked_events: u64,
}

pub struct IngestMonitor {
    feed: LinkState,
    node: LinkState,
    clock: BlockClock,
    leads_ms: VecDeque<f64>,
    feed_gaps: u64,
    feed_missing_blocks: u64,
    feed_confirmed: u64,
    catch_up_blocks: u64,
    hash_mismatches: u64,
    unpaired_blocks: u64,
    pool_events: u64,
    removed_events: u64,
    pool_events_by_kind: BTreeMap<&'static str, u64>,
    requote_ms: VecDeque<f64>,
    pub requotes: RequoteCounters,
    lines: Option<mpsc::Sender<String>>,
    sequencer: Option<Sequencer>,
    dropped_lines: u64,
}

pub fn percentile(samples: &VecDeque<f64>, p: f64) -> Option<f64> {
    if samples.is_empty() {
        return None;
    }
    let mut sorted: Vec<f64> = samples.iter().copied().collect();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let rank = ((p / 100.0) * (sorted.len() - 1) as f64).round() as usize;
    sorted.get(rank).copied()
}

fn push_bounded(samples: &mut VecDeque<f64>, value: f64) {
    if samples.len() == LAG_SAMPLES {
        samples.pop_front();
    }
    samples.push_back(value);
}

fn now_ns() -> u64 {
    crate::wal::now_ns()
}

fn opt_hash(hash: Option<B256>) -> Value {
    hash.map_or(Value::Null, |hash| Value::String(hash.to_string()))
}

impl IngestMonitor {
    pub fn new(lines: Option<mpsc::Sender<String>>, sequencer: Option<Sequencer>) -> Self {
        Self {
            feed: LinkState::default(),
            node: LinkState::default(),
            clock: BlockClock::default(),
            leads_ms: VecDeque::new(),
            feed_gaps: 0,
            feed_missing_blocks: 0,
            feed_confirmed: 0,
            catch_up_blocks: 0,
            hash_mismatches: 0,
            unpaired_blocks: 0,
            pool_events: 0,
            removed_events: 0,
            pool_events_by_kind: BTreeMap::new(),
            requote_ms: VecDeque::new(),
            requotes: RequoteCounters::default(),
            lines,
            sequencer,
            dropped_lines: 0,
        }
    }

    fn send_line(&mut self, line: Option<String>) {
        if let (Some(lines), Some(line)) = (&self.lines, line) {
            // Analytics never back-pressures the lane.
            if lines.try_send(line).is_err() {
                self.dropped_lines += 1;
            }
        }
    }

    fn record(&self, source: &str, seq: u64, kind: &str, body: Value) {
        if let Some(sequencer) = &self.sequencer {
            sequencer.record(
                source,
                seq,
                EventBody::Observation {
                    kind: kind.to_owned(),
                    json: body.to_string(),
                },
            );
        }
    }

    fn on_timings(&mut self, timings: Vec<BlockTiming>) {
        for timing in timings {
            if timing.hash_match == Some(false) {
                self.hash_mismatches += 1;
            }
            match timing.lead_ms() {
                Some(lead) if !timing.catch_up => push_bounded(&mut self.leads_ms, lead),
                Some(_) => {}
                None => self.unpaired_blocks += 1,
            }
            let ts = match (timing.feed_recv_ns, timing.node_recv_ns) {
                (Some(feed), Some(node)) => feed.min(node),
                (Some(ns), None) | (None, Some(ns)) => ns,
                (None, None) => continue,
            };
            let mut fields = vec![("block", Field::Int(timing.block as i64))];
            if let Some(feed) = timing.feed_recv_ns {
                fields.push(("feed_recv_ns", Field::Int(feed as i64)));
            }
            if let Some(node) = timing.node_recv_ns {
                fields.push(("node_recv_ns", Field::Int(node as i64)));
            }
            if let Some(lead) = timing.lead_ms() {
                fields.push(("lag_ms", Field::Float(lead)));
            }
            if let Some(matches) = timing.hash_match {
                fields.push(("hash_match", Field::Int(i64::from(matches))));
            }
            let catch_up = if timing.catch_up { "true" } else { "false" };
            let line = questdb::line("rh_blocks", &[("catch_up", catch_up)], &fields, ts);
            self.send_line(line);
        }
    }

    /// Updates metrics for one event; `symbol` names the lane's symbol for pool events.
    pub fn on_event(&mut self, event: &IngestEvent, symbol: Option<&str>) {
        match event {
            IngestEvent::FeedBlock(block) => {
                self.feed.blocks += 1;
                self.feed.first_block_at.get_or_insert_with(Instant::now);
                self.feed.last_block = self.feed.last_block.max(block.number);
                if block.catch_up() {
                    self.catch_up_blocks += 1;
                }
                self.record(
                    FEED_SOURCE,
                    block.number,
                    "rh_block_seen",
                    json!({
                        "number": block.number,
                        "feed_recv_ns": block.feed_recv_ns,
                        "l1_block": block.l1_block,
                        "header_ts": block.header_ts,
                        "kind": block.kind,
                        "block_hash": opt_hash(block.block_hash),
                        "l2_msg_bytes": block.l2_msg_bytes,
                    }),
                );
                let timings = self.clock.feed(block);
                self.on_timings(timings);
            }
            IngestEvent::FeedGap { from, to } => {
                self.feed_gaps += 1;
                self.feed_missing_blocks += to - from + 1;
                self.record(
                    FEED_SOURCE,
                    *from,
                    "rh_feed_gap",
                    json!({"from": from, "to": to}),
                );
            }
            IngestEvent::FeedConfirmed(seq) => self.feed_confirmed = self.feed_confirmed.max(*seq),
            IngestEvent::FeedStatus { connected, detail } => {
                self.feed.connected = *connected;
                self.feed.detail = detail.clone();
            }
            IngestEvent::NodeHead(head) => {
                self.node.blocks += 1;
                self.node.first_block_at.get_or_insert_with(Instant::now);
                self.node.last_block = self.node.last_block.max(head.number);
                self.record(
                    NODE_HEAD_SOURCE,
                    head.number,
                    "rh_head_seen",
                    json!({
                        "number": head.number,
                        "hash": head.hash.to_string(),
                        "timestamp": head.timestamp,
                        "node_recv_ns": head.node_recv_ns,
                    }),
                );
                let timings = self.clock.node(head);
                self.on_timings(timings);
            }
            IngestEvent::Pool(touched) => {
                if symbol.is_none() {
                    self.requotes.untracked_events += 1;
                    return;
                }
                self.pool_events += 1;
                if touched.removed {
                    self.removed_events += 1;
                }
                *self
                    .pool_events_by_kind
                    .entry(touched.kind.as_str())
                    .or_default() += 1;
                self.record(
                    NODE_SOURCE,
                    touched.block,
                    "rh_pool_touched",
                    json!({
                        "pool": touched.pool.id(),
                        "block": touched.block,
                        "log_index": touched.log_index,
                        "kind": touched.kind.as_str(),
                        "removed": touched.removed,
                        "block_hash": touched.block_hash.to_string(),
                        "tx_hash": opt_hash(touched.tx_hash),
                        "recv_ns": touched.recv_ns,
                    }),
                );
                let pool = touched.pool.id();
                let line = questdb::line(
                    "rh_pool_events",
                    &[
                        ("pool", &pool),
                        ("kind", touched.kind.as_str()),
                        ("symbol", symbol.unwrap_or_default()),
                    ],
                    &[
                        ("block", Field::Int(touched.block as i64)),
                        ("log_index", Field::Int(touched.log_index as i64)),
                        ("removed", Field::Int(i64::from(touched.removed))),
                    ],
                    touched.recv_ns,
                );
                self.send_line(line);
            }
            IngestEvent::NodeStatus { connected, detail } => {
                self.node.connected = *connected;
                self.node.detail = detail.clone();
            }
        }
    }

    pub fn on_requote(&mut self, requote: &Requote, ok: bool, elapsed: Duration, remarked: usize) {
        if !ok {
            self.requotes.failed += 1;
        } else if let Some(reason) = requote.full {
            *self.requotes.full.entry(reason.as_str()).or_default() += 1;
        } else {
            self.requotes.event += 1;
            push_bounded(&mut self.requote_ms, elapsed.as_secs_f64() * 1e3);
        }
        self.requotes.remarked += remarked as u64;
    }

    pub fn on_already_fresh(&mut self) {
        self.requotes.already_fresh += 1;
    }

    fn lead_summary(&self) -> String {
        match (
            percentile(&self.leads_ms, 50.0),
            percentile(&self.leads_ms, 95.0),
        ) {
            (Some(p50), Some(p95)) => format!(
                "feed lead p50 {p50:.0} ms p95 {p95:.0} ms over {} blocks",
                self.leads_ms.len()
            ),
            _ => "feed lead: no paired blocks yet".to_owned(),
        }
    }

    pub fn report_health(&self, radar: &Radar, feed_enabled: bool, node_enabled: bool) {
        if feed_enabled {
            radar.set_health(
                "rh feed",
                self.feed.connected,
                format!(
                    "{}; block {} ({:.1}/s), {} gaps ({} blocks missing), confirmed {}, {} catch-up",
                    self.feed.detail,
                    self.feed.last_block,
                    self.feed.rate(),
                    self.feed_gaps,
                    self.feed_missing_blocks,
                    self.feed_confirmed,
                    self.catch_up_blocks
                ),
            );
        }
        if node_enabled {
            radar.set_health(
                "rh node",
                self.node.connected,
                format!(
                    "{}; head {} ({:.1}/s); {}; {} pool events ({} removed); {} hash mismatches",
                    self.node.detail,
                    self.node.last_block,
                    self.node.rate(),
                    self.lead_summary(),
                    self.pool_events,
                    self.removed_events,
                    self.hash_mismatches
                ),
            );
        }
        radar.set_health(
            "rh requotes",
            self.requotes.failed == 0 || self.requotes.event > 0,
            self.requote_summary(),
        );
    }

    fn requote_summary(&self) -> String {
        let full: Vec<String> = self
            .requotes
            .full
            .iter()
            .map(|(reason, count)| format!("{reason} {count}"))
            .collect();
        format!(
            "event-driven {} (p50 {:.0} ms), full {} [{}], failed {}, already-fresh {}, re-marked {}",
            self.requotes.event,
            percentile(&self.requote_ms, 50.0).unwrap_or(f64::NAN),
            self.requotes.full.values().sum::<u64>(),
            full.join(", "),
            self.requotes.failed,
            self.requotes.already_fresh,
            self.requotes.remarked
        )
    }

    /// One-line stderr summary for operators and live verification.
    pub fn summary(&self) -> String {
        format!(
            "rh ingest: feed {} blk ({:.2}/s, last {}, gaps {}/{} blk) | node {} heads ({:.2}/s, last {}) | {} | unpaired {} hash-mismatch {} | pool events {} {:?} removed {} untracked {} | requotes {} | ilp dropped {}",
            self.feed.blocks,
            self.feed.rate(),
            self.feed.last_block,
            self.feed_gaps,
            self.feed_missing_blocks,
            self.node.blocks,
            self.node.rate(),
            self.node.last_block,
            self.lead_summary(),
            self.unpaired_blocks,
            self.hash_mismatches,
            self.pool_events,
            self.pool_events_by_kind,
            self.removed_events,
            self.requotes.untracked_events,
            self.requote_summary(),
            self.dropped_lines,
        )
    }
}

// ---------------------------------------------------------------------------
// Source tasks

fn backoff_after(connected_for: Option<Duration>, current: Duration, max: Duration) -> Duration {
    // A connection that lived a while resets the backoff.
    if connected_for.is_some_and(|lived| lived >= Duration::from_secs(60)) {
        Duration::from_secs(2)
    } else {
        (current * 2).min(max)
    }
}

/// Sequencer feed client; runs until the receiver is dropped.
pub async fn run_feed(url: String, tx: mpsc::Sender<IngestEvent>) {
    let mut tracker = SeqTracker::default();
    let mut delay = Duration::from_secs(2);
    loop {
        let mut headers = vec![("Arbitrum-Feed-Client-Version", "2".to_owned())];
        if let Some(next) = tracker.next_expected() {
            // Ask the relay to replay what we missed while disconnected.
            headers.push(("Arbitrum-Requested-Sequence-Number", next.to_string()));
        }
        let connected_at = Instant::now();
        let (reason, forced_wait) =
            match tokio::time::timeout(Duration::from_secs(15), ws_client::connect(&url, &headers))
                .await
            {
                Err(_) => ("connect timed out".to_owned(), None),
                Ok(Err(error)) => match error.downcast_ref::<HandshakeRejected>() {
                    // Rejections escalate to an hour-long IP block: never retry fast.
                    Some(rejected) => (
                        format!("{rejected}"),
                        Some(
                            rejected
                                .retry_after
                                .unwrap_or(Duration::from_secs(300))
                                .clamp(Duration::from_secs(60), Duration::from_secs(7_200)),
                        ),
                    ),
                    None => (format!("connect failed: {error:#}"), None),
                },
                Ok(Ok(mut conn)) => {
                    let detail = format!(
                        "connected ({})",
                        conn.extensions.as_deref().unwrap_or("no compression")
                    );
                    if tx
                        .send(IngestEvent::FeedStatus {
                            connected: true,
                            detail,
                        })
                        .await
                        .is_err()
                    {
                        return;
                    }
                    match feed_session(&mut conn, &mut tracker, &tx).await {
                        Ok(reason) => (reason, None),
                        Err(_) => return, // receiver gone
                    }
                }
            };
        let lived = connected_at.elapsed();
        delay = backoff_after(Some(lived), delay, Duration::from_secs(300));
        let wait = forced_wait.unwrap_or(delay);
        eprintln!(
            "Robinhood feed: {reason}; reconnecting in {}s",
            wait.as_secs()
        );
        if tx
            .send(IngestEvent::FeedStatus {
                connected: false,
                detail: format!("{reason}; retry in {}s", wait.as_secs()),
            })
            .await
            .is_err()
        {
            return;
        }
        tokio::time::sleep(wait).await;
    }
}

/// Returns the disconnect reason, or `Err` when the event receiver is gone.
async fn feed_session(
    conn: &mut ws_client::WsConn,
    tracker: &mut SeqTracker,
    tx: &mpsc::Sender<IngestEvent>,
) -> std::result::Result<String, ()> {
    loop {
        let incoming = match tokio::time::timeout(STALL_TIMEOUT, conn.recv()).await {
            Err(_) => return Ok(format!("no data for {}s", STALL_TIMEOUT.as_secs())),
            Ok(Err(error)) => return Ok(format!("read failed: {error:#}")),
            Ok(Ok(incoming)) => incoming,
        };
        let recv_ns = now_ns();
        let text = match incoming {
            Incoming::Text(text) => text,
            Incoming::Binary(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            Incoming::Ping(payload) => {
                if let Err(error) = conn.send_pong(&payload).await {
                    return Ok(format!("pong failed: {error:#}"));
                }
                continue;
            }
            Incoming::Pong => continue,
            Incoming::Close(code) => {
                let _ = conn.close().await;
                return Ok(format!("server closed ({code:?})"));
            }
        };
        let frame = match parse_feed_frame(&text, recv_ns) {
            Ok(frame) => frame,
            Err(error) => {
                eprintln!("Robinhood feed frame ignored: {error:#}");
                continue;
            }
        };
        if let Some(confirmed) = frame.confirmed {
            tx.send(IngestEvent::FeedConfirmed(confirmed))
                .await
                .map_err(|_| ())?;
        }
        for block in frame.blocks {
            match tracker.observe(block.number) {
                SeqCheck::Stale => continue,
                SeqCheck::Gap { from, to } => {
                    tx.send(IngestEvent::FeedGap { from, to })
                        .await
                        .map_err(|_| ())?;
                }
                SeqCheck::First | SeqCheck::Next => {}
            }
            tx.send(IngestEvent::FeedBlock(block))
                .await
                .map_err(|_| ())?;
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SubKind {
    Heads,
    Logs,
}

struct NodeSession {
    next_id: u64,
    pending: HashMap<u64, SubKind>,
    subs: HashMap<String, SubKind>,
    announced: bool,
}

impl NodeSession {
    fn request(&mut self, method: &str, params: Value, kind: Option<SubKind>) -> Message {
        let id = self.next_id;
        self.next_id += 1;
        if let Some(kind) = kind {
            self.pending.insert(id, kind);
        }
        Message::Text(
            json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string(),
        )
    }
}

/// Node WebSocket client: newHeads plus log filters for the tracked pools.
/// Resubscribes the log filters whenever `pools` changes.
pub async fn run_node(
    url: String,
    mut pools: watch::Receiver<Vec<TrackedPool>>,
    tx: mpsc::Sender<IngestEvent>,
) {
    let mut delay = Duration::from_secs(1);
    loop {
        let connected_at = Instant::now();
        let reason = match tokio::time::timeout(
            Duration::from_secs(15),
            tokio_tungstenite::connect_async(url.as_str()),
        )
        .await
        {
            Err(_) => "connect timed out".to_owned(),
            Ok(Err(error)) => format!("connect failed: {error}"),
            Ok(Ok((socket, _))) => match node_session(socket, &mut pools, &tx).await {
                Ok(reason) => reason,
                Err(()) => return,
            },
        };
        delay = backoff_after(Some(connected_at.elapsed()), delay, Duration::from_secs(60));
        eprintln!(
            "Robinhood node WS: {reason}; reconnecting in {}s",
            delay.as_secs()
        );
        if tx
            .send(IngestEvent::NodeStatus {
                connected: false,
                detail: format!("{reason}; retry in {}s", delay.as_secs()),
            })
            .await
            .is_err()
        {
            return;
        }
        tokio::time::sleep(delay).await;
    }
}

async fn node_session<S>(
    socket: tokio_tungstenite::WebSocketStream<S>,
    pools: &mut watch::Receiver<Vec<TrackedPool>>,
    tx: &mpsc::Sender<IngestEvent>,
) -> std::result::Result<String, ()>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let (mut writer, mut reader) = socket.split();
    let mut session = NodeSession {
        next_id: 1,
        pending: HashMap::new(),
        subs: HashMap::new(),
        announced: false,
    };
    let mut dedupe = LogDeduper::new(8_192);
    let mut outgoing =
        vec![session.request("eth_subscribe", json!(["newHeads"]), Some(SubKind::Heads))];
    let tracked = pools.borrow_and_update().clone();
    for filter in log_filters(&tracked) {
        outgoing.push(session.request(
            "eth_subscribe",
            json!(["logs", filter]),
            Some(SubKind::Logs),
        ));
    }
    let mut filter_count = tracked.len();
    for message in outgoing {
        if let Err(error) = writer.send(message).await {
            return Ok(format!("subscribe failed: {error}"));
        }
    }
    let mut ping = tokio::time::interval(Duration::from_secs(15));
    ping.tick().await;
    loop {
        tokio::select! {
            changed = pools.changed() => {
                if changed.is_err() {
                    return Err(());
                }
                let tracked = pools.borrow_and_update().clone();
                let old: Vec<String> = session
                    .subs
                    .iter()
                    .filter(|(_, kind)| **kind == SubKind::Logs)
                    .map(|(id, _)| id.clone())
                    .collect();
                let mut outgoing = Vec::new();
                for id in old {
                    session.subs.remove(&id);
                    outgoing.push(session.request("eth_unsubscribe", json!([id]), None));
                }
                session.pending.retain(|_, kind| *kind != SubKind::Logs);
                for filter in log_filters(&tracked) {
                    outgoing.push(session.request("eth_subscribe", json!(["logs", filter]), Some(SubKind::Logs)));
                }
                filter_count = tracked.len();
                session.announced = false;
                for message in outgoing {
                    if let Err(error) = writer.send(message).await {
                        return Ok(format!("resubscribe failed: {error}"));
                    }
                }
            }
            _ = ping.tick() => {
                if let Err(error) = writer.send(Message::Ping(Vec::new())).await {
                    return Ok(format!("ping failed: {error}"));
                }
            }
            incoming = tokio::time::timeout(STALL_TIMEOUT, reader.next()) => {
                let text = match incoming {
                    Err(_) => return Ok(format!("no data for {}s", STALL_TIMEOUT.as_secs())),
                    Ok(None) => return Ok("stream ended".to_owned()),
                    Ok(Some(Err(error))) => return Ok(format!("read failed: {error}")),
                    Ok(Some(Ok(Message::Text(text)))) => text,
                    Ok(Some(Ok(Message::Ping(payload)))) => {
                        if let Err(error) = writer.send(Message::Pong(payload)).await {
                            return Ok(format!("pong failed: {error}"));
                        }
                        continue;
                    }
                    Ok(Some(Ok(Message::Close(frame)))) => return Ok(format!("server closed: {frame:?}")),
                    Ok(Some(Ok(_))) => continue,
                };
                let recv_ns = now_ns();
                match parse_node_message(&text) {
                    Ok(NodeMessage::Ack { id, result }) => {
                        if let Some(kind) = session.pending.remove(&id) {
                            let Some(sub) = result.as_str() else {
                                return Ok(format!("subscription {id} returned {result}"));
                            };
                            session.subs.insert(sub.to_owned(), kind);
                        }
                        if !session.announced && session.pending.is_empty() {
                            session.announced = true;
                            tx.send(IngestEvent::NodeStatus {
                                connected: true,
                                detail: format!("subscribed newHeads + logs for {filter_count} pools"),
                            })
                            .await
                            .map_err(|_| ())?;
                        }
                    }
                    Ok(NodeMessage::Failed { id, error }) => {
                        if session.pending.contains_key(&id) {
                            return Ok(format!("subscription {id} refused: {error}"));
                        }
                    }
                    Ok(NodeMessage::Notification { subscription, result }) => {
                        match session.subs.get(&subscription) {
                            Some(SubKind::Heads) => match parse_head(&result, recv_ns) {
                                Ok(head) => tx.send(IngestEvent::NodeHead(head)).await.map_err(|_| ())?,
                                Err(error) => eprintln!("Robinhood node head ignored: {error:#}"),
                            },
                            Some(SubKind::Logs) => match classify_log(&result, recv_ns) {
                                Ok(Some(touched)) if dedupe.first_sighting(&touched) => {
                                    tx.send(IngestEvent::Pool(touched)).await.map_err(|_| ())?;
                                }
                                Ok(_) => {}
                                Err(error) => eprintln!("Robinhood node log ignored: {error:#}"),
                            },
                            // Late notifications for a subscription we just replaced.
                            None => {}
                        }
                    }
                    Ok(NodeMessage::Other) => {}
                    Err(error) => eprintln!("Robinhood node message ignored: {error:#}"),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FEED_A: &str = include_str!("../tests/fixtures/rh_ingest/feed_frame_a.json");
    const FEED_B: &str = include_str!("../tests/fixtures/rh_ingest/feed_frame_b.json");
    const FEED_CONFIRMED: &str = include_str!("../tests/fixtures/rh_ingest/feed_confirmed.json");
    const HEAD: &str = include_str!("../tests/fixtures/rh_ingest/node_newheads.json");
    const ACK: &str = include_str!("../tests/fixtures/rh_ingest/node_subscribe_ack.json");
    const V4_SWAP: &str = include_str!("../tests/fixtures/rh_ingest/node_log_v4_swap.json");
    const V4_MODIFY: &str =
        include_str!("../tests/fixtures/rh_ingest/node_log_v4_modify_liquidity.json");
    const V3_SWAP: &str = include_str!("../tests/fixtures/rh_ingest/node_log_v3_swap.json");
    const V3_BURN: &str = include_str!("../tests/fixtures/rh_ingest/node_log_v3_burn.json");

    fn notification_result(text: &str) -> Value {
        match parse_node_message(text).unwrap() {
            NodeMessage::Notification { result, .. } => result,
            other => panic!("expected a notification, got {other:?}"),
        }
    }

    fn touched(text: &str) -> PoolTouched {
        classify_log(&notification_result(text), 1)
            .unwrap()
            .expect("tracked log kind")
    }

    #[test]
    fn v4_logs_carry_liquidity_numbers_for_pool_health() {
        let swap = touched(V4_SWAP);
        assert_eq!(swap.liquidity_after, Some(10_648_791_681_655_001_095_712));
        assert_eq!(swap.liquidity_delta, None);
        assert_eq!(
            touched(V4_MODIFY).liquidity_delta,
            Some(4_320_794_824_789_649)
        );
        assert_eq!(
            touched(V3_SWAP).liquidity_after,
            None,
            "v3 logs are not decoded"
        );
        // The same ModifyLiquidity log with liquidityDelta = -5 (two's complement word).
        let mut removal = notification_result(V4_MODIFY);
        let data = removal["data"].as_str().unwrap().to_owned();
        let minus_five = format!("{:064x}", U256::MAX - U256::from(4u8));
        removal["data"] = Value::String(format!("{}{}{}", &data[..130], minus_five, &data[194..]));
        let decoded = classify_log(&removal, 1).unwrap().unwrap();
        assert_eq!(
            decoded.liquidity_delta,
            Some(-5),
            "negative deltas are removals"
        );
    }

    #[test]
    fn int256_deltas_saturate_into_i128() {
        assert_eq!(saturating_i128(U256::from(1u8) << 200), i128::MAX);
        assert_eq!(saturating_i128(I256::MIN.into_raw()), i128::MIN);
        assert_eq!(
            saturating_i128(I256::try_from(-7i64).unwrap().into_raw()),
            -7
        );
    }

    #[test]
    fn event_topics_match_the_verified_chain_constants() {
        assert_eq!(
            v4_events::Swap::SIGNATURE_HASH.to_string(),
            "0x40e9cecb9f5f1f1c5b9c97dec2917b7ee92e57ba5563708daca94dd84ad7112f"
        );
        assert_eq!(
            v3_events::Swap::SIGNATURE_HASH.to_string(),
            "0xc42079f94a6350d7e6235f29174924f928cc2ac818eb64fed8004e115fbcca67"
        );
        // Both seen in live Robinhood Chain logs (fixtures below).
        assert_eq!(
            v4_events::ModifyLiquidity::SIGNATURE_HASH.to_string(),
            "0xf208f4912782fd25c7f114ca3723a2d5dd6f3bcc3ac8db5af63baa85f711d5ec"
        );
        assert_eq!(
            v3_events::Burn::SIGNATURE_HASH.to_string(),
            "0x0c396cd989a39f4459b5fa1aed6a9a8dcdbc45908acfd67e028cd568da98982c"
        );
        assert_eq!(
            v3_events::Mint::SIGNATURE_HASH.to_string(),
            "0x7a53080ba414158be7ec69b987b5fb7d07dee101fe85488f0853ae16239d0bde"
        );
    }

    #[test]
    fn parses_captured_feed_frames_and_confirmations() {
        let a = parse_feed_frame(FEED_A, 1_790_788_789_000_000_000).unwrap();
        assert_eq!(a.blocks.len(), 1);
        let block = &a.blocks[0];
        assert_eq!(block.number, 76_689_560);
        assert_eq!(block.l1_block, Some(26_091_745));
        assert_eq!(block.header_ts, Some(1_790_788_788));
        assert_eq!(block.kind, 3, "L2 message");
        assert_eq!(
            block.block_hash.unwrap().to_string(),
            "0xb6f0a74e05791e43985f3b68666e192bca0ef09c0ad0fa2f77030a0338c0357d"
        );
        assert!(block.l2_msg_bytes > 0);
        assert!(!block.catch_up(), "received 1 s after its header timestamp");
        let b = parse_feed_frame(FEED_B, 0).unwrap();
        assert_eq!(
            b.blocks[0].number, 76_689_561,
            "fixtures are consecutive blocks"
        );
        let confirmed = parse_feed_frame(FEED_CONFIRMED, 0).unwrap();
        assert!(confirmed.blocks.is_empty());
        assert_eq!(confirmed.confirmed, Some(76_689_038));
    }

    #[test]
    fn late_feed_blocks_are_flagged_catch_up_but_delayed_inbox_messages_are_not() {
        let mut block = parse_feed_frame(FEED_A, 0).unwrap().blocks.remove(0);
        block.feed_recv_ns = (1_790_788_788 + 60) * 1_000_000_000;
        assert!(block.catch_up());
        // Live 2026-09-30: kind 13/9 blocks arrived 10-30 ms ahead of the node
        // with header timestamps 10+ minutes old (the L1 time).
        block.kind = 13;
        assert!(!block.catch_up());
    }

    #[test]
    fn sequence_tracker_reports_gaps_and_ignores_replays() {
        let mut tracker = SeqTracker::default();
        assert_eq!(tracker.observe(100), SeqCheck::First);
        assert_eq!(tracker.observe(101), SeqCheck::Next);
        assert_eq!(tracker.observe(105), SeqCheck::Gap { from: 102, to: 104 });
        assert_eq!(
            tracker.observe(103),
            SeqCheck::Stale,
            "backlog overlap after a reconnect"
        );
        assert_eq!(tracker.observe(105), SeqCheck::Stale);
        assert_eq!(tracker.observe(106), SeqCheck::Next);
        assert_eq!(tracker.next_expected(), Some(107));
    }

    #[test]
    fn parses_captured_heads_acks_and_pool_logs() {
        assert_eq!(
            parse_node_message(ACK).unwrap(),
            NodeMessage::Ack {
                id: 2,
                result: json!("0xb5c223be1cf7a63fd2c396beae74d1a8")
            }
        );
        let head = parse_head(&notification_result(HEAD), 7).unwrap();
        assert_eq!(
            head.hash.to_string(),
            "0x74986db63d068b0f1d2266294abda6621013dad279bf8e2010e5fe6598f36e29"
        );
        assert!(head.number > 76_000_000 && head.timestamp > 1_790_000_000);

        let swap = touched(V4_SWAP);
        assert_eq!(
            swap.pool,
            TrackedPool::V4(
                B256::from_str(
                    "0x7837ce794b0135c1d515f7cf6e6b96698847a7bcaea8fed5ff9793ff8f395b7d"
                )
                .unwrap()
            )
        );
        assert_eq!(
            (swap.kind, swap.block, swap.log_index, swap.removed),
            (PoolEventKind::Swap, 0x48f33fc, 0x14, false)
        );
        assert_eq!(touched(V4_MODIFY).kind, PoolEventKind::ModifyLiquidity);
        let v3 = touched(V3_SWAP);
        assert!(matches!(v3.pool, TrackedPool::V3(_)) && v3.kind == PoolEventKind::Swap);
        let burn = touched(V3_BURN);
        assert_eq!(
            burn.pool,
            TrackedPool::V3(
                Address::from_str("0xc4a21f9d6485fc5893dd4a491b320a83daf4da1d").unwrap()
            )
        );
        assert_eq!(burn.kind, PoolEventKind::Burn);

        let mut other = notification_result(V4_SWAP);
        other["topics"][0] = json!(format!("{:?}", B256::ZERO));
        assert_eq!(
            classify_log(&other, 0).unwrap(),
            None,
            "untracked event kinds are ignored"
        );
    }

    #[test]
    fn log_filters_target_pool_manager_ids_and_v3_addresses() {
        let id = B256::repeat_byte(0xab);
        let v3 = Address::repeat_byte(0x11);
        let filters = log_filters(&[TrackedPool::V4(id), TrackedPool::V3(v3)]);
        assert_eq!(filters.len(), 2);
        assert_eq!(filters[0]["address"], POOL_MANAGER);
        assert_eq!(filters[0]["topics"][1], json!([id.to_string()]));
        assert_eq!(filters[0]["topics"][0].as_array().unwrap().len(), 2);
        assert_eq!(filters[1]["address"], json!([format!("{v3:#x}")]));
        assert_eq!(filters[1]["topics"][0].as_array().unwrap().len(), 3);
        assert!(log_filters(&[]).is_empty());
    }

    #[test]
    fn reorg_removal_is_not_a_duplicate_of_the_original_log() {
        let original = touched(V4_SWAP);
        let mut removed_json = notification_result(V4_SWAP);
        removed_json["removed"] = json!(true);
        let removed = classify_log(&removed_json, 2).unwrap().unwrap();
        assert!(removed.removed);
        let mut dedupe = LogDeduper::new(16);
        assert!(dedupe.first_sighting(&original));
        assert!(!dedupe.first_sighting(&original), "redelivery is dropped");
        assert!(
            dedupe.first_sighting(&removed),
            "the removal notice must get through"
        );
    }

    fn at(base: Instant, ms: u64) -> Instant {
        base + Duration::from_millis(ms)
    }

    fn pool_event(pool: TrackedPool, block: u64, removed: bool) -> PoolTouched {
        PoolTouched {
            pool,
            block,
            log_index: 0,
            kind: PoolEventKind::Swap,
            removed,
            block_hash: B256::repeat_byte(block as u8),
            tx_hash: None,
            recv_ns: 0,
            liquidity_delta: None,
            liquidity_after: None,
        }
    }

    fn live_scheduler(base: Instant) -> RequoteScheduler {
        let mut scheduler = RequoteScheduler::new(
            Duration::from_millis(150),
            Duration::from_secs(60),
            Duration::from_secs(15),
            50,
        );
        scheduler.set_node_live(true);
        let startup = scheduler.due(base).expect("startup full re-quote");
        assert_eq!(startup.full, Some(FullReason::Startup));
        scheduler.completed(&startup, &[], Some(1_000), base);
        scheduler
    }

    #[test]
    fn dirty_pools_are_requoted_at_most_once_per_debounce_window() {
        let base = Instant::now();
        let mut scheduler = live_scheduler(base);
        let (a, b) = (
            TrackedPool::V4(B256::repeat_byte(1)),
            TrackedPool::V3(Address::repeat_byte(2)),
        );
        assert_eq!(
            scheduler.due(at(base, 10)),
            None,
            "nothing dirty, full not due"
        );
        assert_eq!(
            scheduler.mark(&pool_event(a, 1_001, false)),
            MarkOutcome::Dirty
        );
        assert_eq!(
            scheduler.next_wakeup(at(base, 20)),
            at(base, 150),
            "debounce from the last re-quote"
        );
        assert_eq!(
            scheduler.due(at(base, 100)),
            None,
            "inside the debounce window"
        );
        scheduler.mark(&pool_event(a, 1_003, false));
        scheduler.mark(&pool_event(b, 1_002, false));
        let requote = scheduler.due(at(base, 150)).expect("window elapsed");
        assert_eq!(requote.full, None);
        assert_eq!(
            requote.pools,
            vec![(a, 1_003), (b, 1_002)],
            "coalesced, newest block per pool"
        );
        scheduler.completed(&requote, &[a, b], Some(1_003), at(base, 250));
        scheduler.mark(&pool_event(b, 1_004, false));
        assert_eq!(
            scheduler.due(at(base, 299)),
            None,
            "150 ms since the last re-quote started"
        );
        assert!(scheduler.due(at(base, 300)).is_some());
    }

    #[test]
    fn events_at_or_before_the_quoted_block_are_already_fresh() {
        let base = Instant::now();
        let mut scheduler = live_scheduler(base);
        let pool = TrackedPool::V4(B256::repeat_byte(1));
        assert_eq!(
            scheduler.mark(&pool_event(pool, 999, false)),
            MarkOutcome::AlreadyFresh
        );
        assert_eq!(
            scheduler.mark(&pool_event(pool, 1_000, false)),
            MarkOutcome::AlreadyFresh
        );
        assert_eq!(scheduler.dirty_len(), 0);
    }

    #[test]
    fn a_reorged_log_marks_its_pool_dirty_even_at_an_already_quoted_block() {
        let base = Instant::now();
        let mut scheduler = live_scheduler(base);
        let pool = TrackedPool::V4(B256::repeat_byte(1));
        assert_eq!(
            scheduler.mark(&pool_event(pool, 1_000, true)),
            MarkOutcome::Dirty,
            "our quote at block 1000 may be from the orphaned branch"
        );
        let requote = scheduler.due(at(base, 200)).unwrap();
        assert_eq!(requote.pools, vec![(pool, 1_000)]);
    }

    #[test]
    fn a_quote_older_than_the_event_block_keeps_the_pool_dirty_with_bounded_retries() {
        let base = Instant::now();
        let mut scheduler = live_scheduler(base);
        let pool = TrackedPool::V4(B256::repeat_byte(1));
        scheduler.mark(&pool_event(pool, 1_010, false));
        let mut now = 150;
        for attempt in 0..MAX_REQUOTE_RETRIES {
            let requote = scheduler.due(at(base, now)).expect("pool is still dirty");
            assert_eq!(
                scheduler.completed(&requote, &[pool], Some(1_005), at(base, now)),
                1,
                "attempt {attempt}: quoting RPC is 5 blocks behind the WS node"
            );
            now += 150;
        }
        let requote = scheduler.due(at(base, now)).unwrap();
        assert_eq!(
            scheduler.completed(&requote, &[pool], Some(1_005), at(base, now)),
            0,
            "retries exhausted"
        );
        assert_eq!(scheduler.dirty_len(), 0);
    }

    #[test]
    fn without_a_live_node_it_polls_and_feed_blocks_trigger_full_requotes() {
        let base = Instant::now();
        let mut scheduler = RequoteScheduler::new(
            Duration::from_millis(150),
            Duration::from_secs(60),
            Duration::from_secs(15),
            3,
        );
        let first = scheduler.due(base).unwrap();
        scheduler.completed(&first, &[], Some(10), base);
        assert_eq!(
            scheduler.next_wakeup(at(base, 1)),
            at(base, 15_000),
            "fixed polling cadence"
        );
        scheduler.feed_block();
        scheduler.feed_block();
        assert_eq!(scheduler.due(at(base, 1_000)), None);
        scheduler.feed_block();
        assert_eq!(
            scheduler.due(at(base, 1_000)).unwrap().full,
            Some(FullReason::Feed)
        );
        assert_eq!(
            scheduler.due(at(base, 15_999)),
            None,
            "polling restarts after the feed trigger"
        );
        assert_eq!(
            scheduler.due(at(base, 16_000)).unwrap().full,
            Some(FullReason::Poll)
        );
        scheduler.set_node_live(true);
        assert_eq!(
            scheduler.due(at(base, 16_200)).unwrap().full,
            Some(FullReason::Resubscribed),
            "logs may have been missed before the subscription"
        );
        for _ in 0..10 {
            scheduler.feed_block();
        }
        assert_eq!(
            scheduler.due(at(base, 17_000)),
            None,
            "a live node makes feed triggers unnecessary"
        );
        assert_eq!(
            scheduler.next_wakeup(at(base, 17_000)),
            at(base, 76_200),
            "60 s safety net"
        );
    }

    #[test]
    fn failed_requotes_cool_down_and_retry() {
        let base = Instant::now();
        let mut scheduler = live_scheduler(base);
        let pool = TrackedPool::V4(B256::repeat_byte(1));
        scheduler.mark(&pool_event(pool, 1_001, false));
        let requote = scheduler.due(at(base, 150)).unwrap();
        scheduler.completed(&requote, &[], None, at(base, 400));
        assert_eq!(
            scheduler.dirty_len(),
            1,
            "a failed re-quote keeps the pool dirty"
        );
        assert_eq!(
            scheduler.due(at(base, 1_000)),
            None,
            "1 s cooldown after a failure"
        );
        assert!(scheduler.due(at(base, 1_400)).is_some());
    }

    #[test]
    fn block_clock_pairs_feed_and_node_receipts() {
        let mut feed = parse_feed_frame(FEED_A, 0).unwrap().blocks.remove(0);
        feed.feed_recv_ns = feed.header_ts.unwrap() * 1_000_000_000 + 100_000_000;
        let head = HeadSeen {
            number: feed.number,
            hash: feed.block_hash.unwrap(),
            timestamp: 0,
            node_recv_ns: feed.feed_recv_ns + 700_000_000,
        };
        let mut clock = BlockClock::default();
        assert!(clock.feed(&feed).is_empty(), "waits for the node");
        let timings = clock.node(&head);
        assert_eq!(timings.len(), 1);
        assert_eq!(timings[0].lead_ms(), Some(700.0));
        assert_eq!(timings[0].hash_match, Some(true));

        let lone = BlockSeen {
            number: feed.number + 1,
            ..feed.clone()
        };
        assert!(clock.feed(&lone).is_empty());
        let far = HeadSeen {
            number: lone.number + CLOCK_HORIZON_BLOCKS + 1,
            ..head
        };
        let pruned = clock.node(&far);
        assert_eq!(
            pruned.len(),
            1,
            "blocks the node never announced are written alone"
        );
        assert_eq!(
            (pruned[0].block, pruned[0].node_recv_ns),
            (lone.number, None)
        );
    }

    #[test]
    fn percentiles_use_nearest_rank() {
        let samples: VecDeque<f64> = (1..=100).map(f64::from).collect();
        assert_eq!(percentile(&samples, 50.0), Some(51.0));
        assert_eq!(percentile(&samples, 95.0), Some(95.0));
        assert_eq!(percentile(&VecDeque::new(), 50.0), None);
    }

    #[test]
    fn ingest_config_defaults_and_disabling() {
        let config: IngestConfig = toml::from_str("").unwrap();
        assert_eq!(config.feed_url(), Some(DEFAULT_FEED_URL));
        assert!(config.node_ws_url().is_some());
        assert_eq!(
            (
                config.debounce_ms,
                config.full_refresh_ms,
                config.feed_trigger_every_blocks
            ),
            (150, 60_000, 50)
        );
        let off: IngestConfig = toml::from_str("feed_url = \"\"\nnode_ws_url = \"\"").unwrap();
        assert_eq!((off.feed_url(), off.node_ws_url()), (None, None));
        let own: IngestConfig = toml::from_str("node_ws_url = \"ws://10.0.0.5:8548\"").unwrap();
        assert_eq!(own.node_ws_url(), Some("ws://10.0.0.5:8548"));
        own.validate().unwrap();
    }
}
