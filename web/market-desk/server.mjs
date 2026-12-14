import { createHash, randomBytes } from "node:crypto";
import { gzip as gzipCallback } from "node:zlib";
import { promisify } from "node:util";
import { createServer } from "node:http";
import { readFile, writeFile, mkdir, rename, unlink } from "node:fs/promises";
import { readFileSync as fsReadFileSync, realpathSync, writeFileSync } from "node:fs";
import { dirname, extname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { Worker } from "node:worker_threads";
import { symbolKey, shortTags, displayText, MAX_DISPLAY_LENGTH } from "./symbol-key.mjs";
import { CaptureStore } from "./capture-store.mjs";
import { createCaptureWriter } from "./capture-writer.mjs";
import { createStorageMonitor } from "./capture-storage.mjs";
import { parseTrustedAnchors, trustedAnchor } from "./chain-trust.mjs";
import { scaleUnits } from "./lossless.mjs";
import { loadFeedRegistry, findRoundAt, readLatestRound, oracleObservation, feedForToken, probeEquityToken, decodeRound as decodeRoundHex } from "./chainlink.mjs";
import { probeCapabilities, readWatermarks, canonicality } from "./finality.mjs";
import { fetchLogsByBlockHash, TRUST_TIERS } from "./block-fetch.mjs";
import { composeVerdict } from "./verify.mjs";
import { renderBadge } from "./verify-badge.mjs";
import { renderVerifyPage, renderLookupPage } from "./verify-page.mjs";
import { createStockPulse } from "./stock-pulse.mjs";
import { createStockFlow } from "./stock-flow.mjs";
import { createParticipants } from "./participants.mjs";
import { parseVerificationKey, verifyPrivyIdentityToken } from "./privy-auth.mjs";
import { quoteMomentum } from "./stock-quote-momentum.mjs";
import { waitForRpcBudget } from "./rpc-budget.mjs";
import { createLimiter } from "./rate-limit.mjs";
import { createOfficialStockRegistry } from './official-stocks.mjs';
import { createIssuerRegistry } from "./issuer-registry.mjs";
import { swapLegs, topicAddress, decimalAmount, V2_SWAP_TOPIC, V3_SWAP_TOPIC, CL_SWAP_EXTENDED_TOPIC, V4_SWAP_TOPIC, V4_POOL_MANAGER } from "./swap-legs.mjs";
import { PoolRegistry, SUPPORTED_POOL_FACTORIES } from "./pool-registry.mjs";
import { prepareVerifiedBlock, walletSettlementVerified } from "./verified-ingestion.mjs";
import { readBlockSnapshot, fetchConsistentBlock } from "./market-snapshot.mjs";
import { createRhtrenchesFeed } from "./rhtrenches-feed.mjs";
import { createHyperliquidFeed } from "./hyperliquid-feed.mjs";
import { createHyperliquidTape } from "./hyperliquid-tape.mjs";
import { createVenueFills } from "./hyperliquid-venue-fills.mjs";
import { createForecastFeed } from "./forecast-feed.mjs";
import { summarizeLiveActivity } from "./live-activity.mjs";
import { createAccountingProjection } from './accounting-projection.mjs';
import { buildTokenTrail } from './token-trail.mjs';
import { coverageDimensions } from "./coverage.mjs";
import { createLiveAnalytics } from "./live-analytics.mjs";
import { createStockQuoteClient } from './stock-quotes.mjs';
import { composeStockTape } from './stock-tape.mjs';
import { createStockActivityClient } from './stock-activity.mjs';
import { sendBounded } from './websocket-output.mjs';
import { findForkPoint as findStoredForkPoint } from "./fork-point.mjs";
import { publicFile, safeDecode, clientAddress, originConfigError, createStaticCache, createResponseCache } from "./http-surface.mjs";
import { composeStockBuyers, composeStocks } from "./stocks.mjs";
import { repriceCapture } from "./reprice.mjs";
import { buildAgentTools } from "./agent-tools.mjs";
import { readPublicResearch } from "./research-public.mjs";
import { createMcpHttpHandler } from "./agent-mcp.mjs";
import { parsePlatformContracts, trackedEntries, watchAssets, balanceCalls, readBalances, composeTreasuryReport } from "./platform-contracts.mjs";

const ROOT = dirname(fileURLToPath(import.meta.url));
const PORT = Number(process.env.PORT || 8123);
const HOST = process.env.HOST || "127.0.0.1";
const RPC_HTTP_URL = process.env.RPC_HTTP_URL || "https://robinhood-rpc.publicnode.com";
const RPC_WS_URL = process.env.RPC_WS_URL === "" ? "" : (process.env.RPC_WS_URL || "wss://robinhood-rpc.publicnode.com");
const EXPECTED_CHAIN_ID = Number(process.env.CHAIN_ID || 4663);
const RPC_DISABLED = process.env.RPC_DISABLED === "1";
const DEMO_MODE = process.env.DEMO_MODE === "1" || (RPC_DISABLED && process.env.DEMO_MODE !== "0");
const HISTORY_RPC_URL = process.env.HISTORY_RPC_HTTP_URL || RPC_HTTP_URL;
const HISTORY_ARCHIVE = Boolean(process.env.HISTORY_RPC_HTTP_URL);
const SNAPSHOT_POLICY = { chainId: EXPECTED_CHAIN_ID, preferSafe: process.env.SNAPSHOT_PREFER_SAFE === "1", confirmations: Math.max(1, Number(process.env.SNAPSHOT_CONFIRMATIONS || 20)) };
const HISTORY_POLICY = { ...SNAPSHOT_POLICY, preferSafe: process.env.HISTORY_PREFER_SAFE === "1" || HISTORY_ARCHIVE };
const HISTORY_START_BLOCK = process.env.HISTORY_START_BLOCK ? Number(process.env.HISTORY_START_BLOCK) : null;
const HISTORY_BATCH_BLOCKS = Math.max(1, Number(process.env.HISTORY_BATCH_BLOCKS || 5));
const HISTORY_POLL_MS = Math.max(1000, Number(process.env.HISTORY_POLL_MS || 5000));
let poolRegistry = new PoolRegistry();
// Public tape addresses become candidates after a block-pinned probe.
// Only the official directory authenticates an issuer.
const STOCK_CATALOG_PROBES_PER_RUN = Math.max(1, Number(process.env.STOCK_CATALOG_PROBES_PER_RUN || 8));
const stockCatalog = { candidates: new Map(), snapshot: null, verified: 0, last_attempt_at: null, last_success_at: null, last_error: null, running: false };
const referenceTape = createRhtrenchesFeed({
  webSocketFactory: url => new WebSocket(url),
  onUpdate: data => { collectStockCatalogCandidates(data?.tape); scheduleReferenceBroadcast(data); },
});
// The reference snapshot (up to 500 rows) went to every client on every upstream
// message. It is now sent at most once per REFERENCE_BROADCAST_MS and only when it changed.
const REFERENCE_BROADCAST_MS = Math.max(250, Number(process.env.REFERENCE_BROADCAST_MS || 2_000));
let referencePending = null, referenceTimer = null, referenceSentAt = 0, referenceSignature = null;
function referenceFingerprint(data) {
  const rows = Array.isArray(data?.tape) ? data.tape : [];
  return `${data?.revision ?? ""}:${rows.length}:${rows[0]?.id ?? rows[0]?.tx ?? ""}:${rows.at(-1)?.id ?? rows.at(-1)?.tx ?? ""}:${data?.stale ?? ""}:${data?.fetched_at ?? data?.received_at ?? ""}`;
}
function scheduleReferenceBroadcast(data) {
  referencePending = data;
  if (referenceTimer) return;
  const send = () => {
    referenceTimer = null;
    const pending = referencePending; referencePending = null;
    if (!pending) return;
    const signature = referenceFingerprint(pending);
    if (signature === referenceSignature) return;
    referenceSignature = signature; referenceSentAt = Date.now();
    broadcast({ type: "reference-update", data: pending });
  };
  const wait = Math.max(0, referenceSentAt + REFERENCE_BROADCAST_MS - Date.now());
  if (!wait) send(); else { referenceTimer = setTimeout(send, wait); referenceTimer.unref?.(); }
}
const hyperliquidFeed = createHyperliquidFeed();
const hyperliquidTape = createHyperliquidTape();
const hyperliquidVenue = createVenueFills();
const forecastFeed = createForecastFeed();
let chainValidated = false;
let marketSnapshot = null;
let activePoolProofs = new Map();
const observedPoolIdentities = new Set();
const confirmedPrices = new Map();
const processing = { last_block: null, last_ts: null, last_error: null, verified_block: null, verification_error: null, metadata_error: null };
const history = { from: HISTORY_START_BLOCK, to: null, next_missing: null, running: false, error: null, scanned: 0 };
let historyTimer = null;
let historyRefreshAt = 0;
const accountingRows = new Map();
const observedAnalyticsRows = new Map();
let oracleEnrichments = 0;
const MAX_ACCOUNTING_FILLS = Math.max(500, Number(process.env.MAX_ACCOUNTING_FILLS || 50000));
const accountingProjection = createAccountingProjection();
let accountingRevision = 0;
const tokenTrailCache = new Map();
let reorgPending = Promise.resolve();
let reorgEpoch = 0;

// The free public endpoint rate-limits aggressively and refuses multi-block
// eth_getLogs ranges without an address filter, while Robinhood Chain produces
// roughly ten blocks per second. Exhaustive indexing is therefore impossible
// here: we pace every HTTP call through one budget and sample blocks instead.
const MIN_RPC_INTERVAL_MS = Math.max(50, Number(process.env.MIN_RPC_INTERVAL_MS || 200));
const MAX_RPC_INTERVAL_MS = Math.max(MIN_RPC_INTERVAL_MS, Number(process.env.MAX_RPC_INTERVAL_MS || 15_000));
const POLL_MS = Math.max(1_000, Number(process.env.RPC_POLL_MS || 3_000));
const MAX_NEW_TOKENS_PER_BLOCK = Math.max(0, Number(process.env.MAX_NEW_TOKENS_PER_BLOCK || 3));
const STATE_PATH = process.env.STATE_PATH || join(ROOT, "runtime", "state.json");
// Legacy interface-compatible candidates persist here. They are NOT issuer proof. "" disables.
const ISSUER_REGISTRY_PATH = process.env.ISSUER_REGISTRY_PATH === "" ? null : resolve(ROOT, process.env.ISSUER_REGISTRY_PATH || "runtime/issuers.json");
const CAPTURE_DB_PATH = process.env.CAPTURE_DB_PATH === ""
  ? null
  : (process.env.CAPTURE_DB_PATH || join(ROOT, "runtime", "capture.sqlite"));
// Height window kept in capture.sqlite. 100,000 blocks is ~2.8 h at ~10 blocks/s
// and ~4 GB at the measured ~0.43 MB/s. 0 = keep everything (unbounded; it grew
// ~36 GB/day in the 2026-09-29 measurement), so it must be asked for explicitly.
const CAPTURE_RETENTION_BLOCKS = Math.max(0, Number(process.env.CAPTURE_RETENTION_BLOCKS ?? 100_000));
const CAPTURE_PRUNE_SLICE_BLOCKS = Math.max(1, Number(process.env.CAPTURE_PRUNE_SLICE_BLOCKS || 2_000));
// How long /api/status and the status broadcast may reuse the last capture
// stats row. 0 recomputes on every committed block, which blocked the event
// loop for 16-19 s per block on a 13 GB capture.
const CAPTURE_STATS_MAX_AGE_MS = Math.max(0, Number(process.env.CAPTURE_STATS_MAX_AGE_MS ?? 15_000));
const DATA_NAMES = ["status", "overview", "tape", "closed", "traders", "tokens", "flow", "radar"];
const TRANSFER_TOPIC = "0xddf252ad1be2c89b69c2b068fc378daa952ba7f163c4a11628f55a4df523b3ef";
const ZERO_ADDRESS = "0x0000000000000000000000000000000000000000";
const MAX_TAPE = 500;

// Swap events observed on chain 4663 on 2026-09-04: Uniswap V4 carries the most
// volume through its PoolManager singleton, V3 across many pools, V2 marginal.
const SWAP_TOPICS = {
  [V2_SWAP_TOPIC]: "v2",
  [V3_SWAP_TOPIC]: "v3",
  [CL_SWAP_EXTENDED_TOPIC]: "v3",
  [V4_SWAP_TOPIC]: "v4",
};

function supportedSwap(log) {
  const topic = log.topics?.[0];
  return Boolean(SWAP_TOPICS[topic])
    && (topic !== V4_SWAP_TOPIC || log.address?.toLowerCase() === V4_POOL_MANAGER);
}

// Stamped on every fill row. Bump it when leg pairing or pricing changes: a
// restart then rebuilds the fill projection from the raw events (reprice.mjs).
const DECODER_VERSION = "swap-legs/v9-verified-history";

// Dollar anchors are chain-specific contract identities, never self-declared
// symbols. A hostile contract can call itself USDG; it cannot acquire this
// address. Symbol/decimal checks still fail closed if the configured contract's
// metadata does not match the reviewed deployment.
const TRUSTED_ANCHORS = parseTrustedAnchors(process.env.TRUSTED_ANCHORS
  || "USDG:0x5fc5360d0400a0fd4f2af552add042d716f1d168:6");

// The chain's wrapped native coin. A V4 pool whose currency0 is the native
// currency settles that side without a Transfer log: the counterparty's wrap
// or unwrap of the exact amount identifies it, and this address lets the leg
// be synthesised from the Swap delta when no wrap happened. Observed on chain
// 4663 (RECON/dd-2026-09-05/ozzy/artifacts/sell-proceeds.json). "" disables.
const WRAPPED_NATIVE = process.env.WRAPPED_NATIVE === "" ? null
  : (process.env.WRAPPED_NATIVE || "0x0bd7d308f8e1639fab988df18a8011f41eacad73").toLowerCase();

// A derived price is only trusted while it is fresh; the chain makes ~10 blocks
// per second, so this is a window of roughly a minute.
const PRICE_TTL_BLOCKS = Math.max(1, Number(process.env.PRICE_TTL_BLOCKS || 600));

// Tokenised equities on this chain name themselves "<Company> • Robinhood Token"
// ("IBM • Robinhood Token"), while memecoins squatting the same ticker use a
// backronym ("I BUY MEMES"). The marker is a naming convention the issuer uses,
// NOT an authenticated allowlist: any contract may declare the same name, so it
// is reported as an observation and never as proof.
const ISSUER_NAME_MARKER = process.env.ISSUER_NAME_MARKER || "• Robinhood Token";

// How far a price may travel from a stablecoin before it is refused outright.
const MAX_PRICE_HOPS = Math.max(1, Number(process.env.MAX_PRICE_HOPS || 3));

// How long a token that failed metadata resolution is left alone before being
// retried, so one broken contract cannot keep consuming the per-block budget.
const METADATA_RETRY_BLOCKS = Math.max(1, Number(process.env.METADATA_RETRY_BLOCKS || 5_000));

// Push-based log ingest. eth_subscribe("logs") delivers every matching log over
// the socket already held for newHeads: measured at ~668 logs/second with no
// HTTP request and no rate limiting, which is what makes complete block
// coverage possible on a free endpoint. Set LOG_STREAM=0 to force the older
// HTTP sampler.
const LOG_STREAM = process.env.LOG_STREAM !== "0";
// A block is complete once a later block's logs arrive; this timer is the
// backstop for the final block of a quiet stretch.
const LOG_FLUSH_MS = Math.max(100, Number(process.env.LOG_FLUSH_MS || 1_500));
const FILL_BATCH_MS = Math.max(50, Number(process.env.FILL_BATCH_MS || 250));
// Complete coverage turns the tape into a firehose; a floor keeps it readable.
// 0 admits every priced trade.
const MIN_TAPE_USD = Math.max(0, Number(process.env.MIN_TAPE_USD || 0));
const MAX_METADATA_BATCH = Math.max(1, Number(process.env.MAX_METADATA_BATCH || 12));
// The non-archive window measured ~100-200 blocks, so a longer outage cannot be
// replayed from this endpoint at all.
const MAX_BACKFILL_BLOCKS = Math.max(1, Number(process.env.MAX_BACKFILL_BLOCKS || 150));
// Reads the newest blocks over HTTP so the tape is current while the delayed
// stream supplies complete coverage behind it. Set HEAD_TRACKER=0 to disable.
const HEAD_TRACKER = process.env.HEAD_TRACKER !== "0";
const HEAD_TRACKER_OFFSET = Math.max(0, Number(process.env.HEAD_TRACKER_OFFSET || 2));
// HTTP sampler: walk forward when close to the head, jump when further behind
// than this. It samples; it never claims exhaustive coverage.
const SAMPLER_MAX_BACKLOG = Math.max(1, Number(process.env.SAMPLER_MAX_BACKLOG || 20));
// A refused eth_subscribe("logs") is usually transient ("Internal error" from
// the provider); ask again with backoff while the sampler covers the head.
const LOG_RESUBSCRIBE_MS = Math.max(1_000, Number(process.env.LOG_RESUBSCRIBE_MS || 15_000));
const LOG_RESUBSCRIBE_MAX_MS = Math.max(LOG_RESUBSCRIBE_MS, Number(process.env.LOG_RESUBSCRIBE_MAX_MS || 300_000));
// The subscription's delay is dynamic: measured at ~1,240 blocks behind at one
// point and at the head an hour later. When the stream is current, a pinned
// HTTP fetch of head-2 is work the stream wins anyway, and indexBlock's dedupe
// discards it after two budget slots were spent. Engage only past this lag.
const HEAD_TRACKER_MIN_LAG = Math.max(0, Number(process.env.HEAD_TRACKER_MIN_LAG || 20));
const MAX_PROCESSED_BLOCKS = Math.max(1_000, Number(process.env.MAX_PROCESSED_BLOCKS || 20_000));
// The main tape churns in ~6 seconds at ~91 trades/second, so a size filter over
// it would show almost nothing at the top end. Trades at or above this floor are
// kept in their own buffer: measured at ~94/min over $10k, so 500 rows is about
// five minutes of large-trade history, and it contains enough $100k and $1M
// trades (roughly 260 and 50 of those 500) for those filters to be usable.
const LARGE_TRADE_USD = Math.max(0, Number(process.env.LARGE_TRADE_USD || 10_000));
const MAX_LARGE_TAPE = Math.max(50, Number(process.env.MAX_LARGE_TAPE || 500));
const MAX_FILLS_PER_BLOCK = Math.max(1, Number(process.env.MAX_FILLS_PER_BLOCK || 40));
const MAX_LOGS_PER_BLOCK = Math.max(1_000, Number(process.env.MAX_LOGS_PER_BLOCK || 20_000));
const MAX_PENDING_FILLS = Math.max(1_000, Number(process.env.MAX_PENDING_FILLS || 5_000));
const MAX_SYMBOL_CONTRACTS_PER_KEY = Math.max(10, Number(process.env.MAX_SYMBOL_CONTRACTS_PER_KEY || 1_000));

const MIME_TYPES = {
  ".css": "text/css; charset=utf-8",
  ".html": "text/html; charset=utf-8",
  ".ico": "image/x-icon",
  ".js": "text/javascript; charset=utf-8",
  ".json": "application/json; charset=utf-8",
  ".md": "text/markdown; charset=utf-8",
  ".mjs": "text/javascript; charset=utf-8",
  ".png": "image/png",
  ".svg": "image/svg+xml",
  ".txt": "text/plain; charset=utf-8",
  ".woff2": "font/woff2",
};

const fixtures = Object.fromEntries(await Promise.all(DATA_NAMES.map(async (name) => [
  name,
  JSON.parse(await readFile(join(ROOT, "data", `${name}.json`), "utf8")),
])));
let captureStore = null;
let captureWriter = null;
let captureError = null;
let observationWorker = null;
let observationSequence = 0;
const observationPending = new Map();
async function capturedObservation(options) {
  if (!captureStore || !CAPTURE_DB_PATH) throw new Error('Local capture is unavailable');
  await reorgPending;
  if (!observationWorker) {
    const worker = new Worker(new URL('./tape-observation-worker.mjs', import.meta.url), {
      workerData: { path: CAPTURE_DB_PATH, chainId: EXPECTED_CHAIN_ID },
    });
    observationWorker = worker;
    worker.on('message', ({ id, result, error }) => {
      const pending = observationPending.get(id);
      if (!pending) return;
      observationPending.delete(id);
      clearTimeout(pending.timer);
      if (pending.reorgEpoch !== reorgEpoch) pending.reject(new Error('Chain reorganization during capture read; retry'));
      else if (error) pending.reject(new Error(error)); else pending.resolve(result);
    });
    const fail = (error) => {
      if (observationWorker !== worker) return;
      for (const pending of observationPending.values()) { clearTimeout(pending.timer); pending.reject(error); }
      observationPending.clear();
      observationWorker = null;
    };
    worker.on('error', fail);
    worker.on('exit', (code) => fail(new Error(`observation worker exited (${code})`)));
  }
  if (observationPending.size >= 8) return Promise.reject(new Error('Too many capture reads in progress'));
  return new Promise((resolve, reject) => {
    const id = ++observationSequence;
    const timer = setTimeout(() => { observationPending.delete(id); reject(new Error('Capture read timed out')); }, 20_000);
    observationPending.set(id, { resolve, reject, timer, reorgEpoch });
    observationWorker.postMessage({ id, options });
  });
}
if (!DEMO_MODE && CAPTURE_DB_PATH) {
  try {
    captureStore = new CaptureStore({
      path: CAPTURE_DB_PATH,
      chainId: EXPECTED_CHAIN_ID,
      retentionBlocks: CAPTURE_RETENTION_BLOCKS,
      statsMaxAgeMs: CAPTURE_STATS_MAX_AGE_MS,
    });
    // Writes go through a worker thread. node:sqlite is synchronous; measured
    // inline on the main thread it saturated the event loop within ~9 minutes
    // (sqlite3_step in most samples, TCP accepts refused). The main-thread
    // store above stays for reads and the rare reorg orphanFrom.
    captureWriter = createCaptureWriter({
      path: CAPTURE_DB_PATH,
      chainId: EXPECTED_CHAIN_ID,
      retentionBlocks: CAPTURE_RETENTION_BLOCKS,
      pruneSliceBlocks: CAPTURE_PRUNE_SLICE_BLOCKS,
      statsEveryMs: CAPTURE_STATS_MAX_AGE_MS,
      onDrop: (numbers, reason) => noteDroppedCapture(numbers, reason),
      flushMs: Number(process.env.CAPTURE_FLUSH_MS || 50),
      flushRecords: Number(process.env.CAPTURE_FLUSH_RECORDS || 500),
      maxQueued: Number(process.env.CAPTURE_QUEUE_MAX || 20_000),
      onOverload: () => { indexer.lastError = "capture writer overloaded: blocks dropped from durable capture; completeness downgraded"; },
    });
    captureWriter.ready.then((ok) => { if (!ok) captureError = captureWriter.stats().last_error || "writer failed to start"; });
  } catch (error) {
    captureError = error.message;
    console.warn(`durable capture disabled: ${error.message}`);
  }
}
// Blocks the writer could not persist (overflow, write failure, restart) become
// gap records. Consecutive heights with one reason coalesce into one range, so
// a restart window costs one ledger row, not one per block.
let droppedCaptureRange = null, droppedCaptureTimer = null;
function flushDroppedCapture() {
  clearTimeout(droppedCaptureTimer); droppedCaptureTimer = null;
  if (droppedCaptureRange) recordGap(droppedCaptureRange);
  droppedCaptureRange = null;
}
function noteDroppedCapture(numbers, reason) {
  for (const number of [...numbers].sort((a, b) => a - b)) {
    const open = droppedCaptureRange;
    if (open && open.reason === reason && number >= open.from && number <= open.to + 50) { open.to = Math.max(open.to, number); continue; }
    flushDroppedCapture();
    droppedCaptureRange = { from: number, to: number, reason };
  }
  if (droppedCaptureRange && !droppedCaptureTimer) { droppedCaptureTimer = setTimeout(flushDroppedCapture, 2_000); droppedCaptureTimer.unref?.(); }
}
let storageGapStart = null;
const captureStorage = captureStore ? createStorageMonitor(dirname(resolve(CAPTURE_DB_PATH)), {
  onChange: (state) => {
    if (state.paused) {
      storageGapStart = indexer.lastBlock;
      if (Number.isSafeInteger(storageGapStart)) recordGap({ from: storageGapStart, to: storageGapStart, reason: state.reason });
      console.warn(state.reason);
    } else if (Number.isSafeInteger(storageGapStart)) {
      recordGap({ from: storageGapStart, to: Math.max(storageGapStart, indexer.lastBlock || 0), reason: "disk reserve interrupted capture; requires backfill" });
      storageGapStart = null;
    }
  },
}) : null;
function capturePaused() { return captureStorage?.snapshot().paused === true; }
// The capture stats scan is O(stored blocks); the writer worker runs it, so
// /api/status reads the latest row instead of scanning on the event loop.
function captureStats() {
  const fromWorker = captureWriter?.storeStats();
  if (fromWorker) return fromWorker;
  if (captureWriter) return { backend: "sqlite-wal", pending: "first stats row not computed yet", retention_blocks: CAPTURE_RETENTION_BLOCKS };
  return captureStore.stats();
}

// --- finality, capabilities, oracle (see INGESTION_RESEARCH.md truth model) ---
// Probed at startup and refreshed; never assumed. A provider that stops serving
// safe/finalized tags downgrades every row's canonicality to "unconfirmed".
const finality = { capabilities: null, watermarks: null, refreshedAt: null };
const WATERMARK_REFRESH_MS = Math.max(5_000, Number(process.env.WATERMARK_REFRESH_MS || 30_000));
const ORACLE_ENABLED = process.env.ORACLE_ENABLED !== "0";
const feedRegistry = (() => {
  try { return loadFeedRegistry(JSON.parse(fsReadFileSync(join(ROOT, "data", "chainlink-feeds.json"), "utf8"))); }
  catch (error) { console.warn(`chainlink feed registry unavailable: ${error.message}`); return { byProxy: new Map(), byBase: new Map(), size: 0 }; }
})();
const currentOracleEquity = new Map(); // Refreshed with market rounds; event-time probes cannot overwrite it.
const equityCache = new Map();      // token -> probeEquityToken result
const verifyCache = new Map();      // token -> { verdict, at }
// Two layers of limiting on the public verification surface. Per client keeps
// one caller from monopolising it; the global probe cap keeps unseen-address
// lookups (each 2-4 live RPC calls) from starving the indexer's own budget.
const VERIFY_RATE_PER_MIN = Math.max(1, Number(process.env.VERIFY_RATE_PER_MIN || 60));
const VERIFY_PROBES_PER_MIN = Math.max(1, Number(process.env.VERIFY_PROBES_PER_MIN || 20));
const VERIFY_BATCH_MAX = Math.max(1, Number(process.env.VERIFY_BATCH_MAX || 25));
// TRUST_PROXY=N: N reverse proxies in front of this server, each appending to X-Forwarded-For ("1" = one proxy).
const TRUSTED_PROXY_HOPS = Math.max(0, Math.floor(Number(process.env.TRUST_PROXY || 0)) || 0);
const TRUST_PROXY = TRUSTED_PROXY_HOPS > 0;
const verifyClientLimiter = createLimiter({ capacity: VERIFY_RATE_PER_MIN, refillPerSecond: VERIFY_RATE_PER_MIN / 60 });
const verifyProbeLimiter = createLimiter({ capacity: VERIFY_PROBES_PER_MIN, refillPerSecond: VERIFY_PROBES_PER_MIN / 60 });
const verifyStats = { requests: 0, batch_requests: 0, live_probes: 0, probes_skipped_budget: 0, rate_limited: 0, badges: 0 };
const VERIFY_SCHEMA = "verify/v1";
const VERIFY_CORS = { "access-control-allow-origin": "*", "access-control-allow-methods": "GET", "access-control-expose-headers": "retry-after, x-ratelimit-remaining" };

function clientKey(request) {
  return clientAddress(request, { trustedHops: TRUSTED_PROXY_HOPS });
}
const roundCache = new Map();       // proxy:phase:round -> decoded round (bounded in use)
const latestRoundCache = new Map(); // proxy -> { round, readAt }
const oracleStats = { enriched: 0, stale: 0, no_round: 0, not_equity: 0, walk_skipped: 0, feeds: feedRegistry.size };
// Historical walk-backs cost up to 24 budgeted calls each; cap them per minute
// so oracle enrichment can never starve the head tracker, which is what keeps
// the tape current. Beyond the cap a fill gets reason "walk-budget".
const ORACLE_WALKS_PER_MINUTE = Math.max(0, Number(process.env.ORACLE_WALKS_PER_MINUTE || 6));
const oracleWalk = { windowStart: 0, used: 0 };
const trustStats = { [TRUST_TIERS.testimony]: 0, [TRUST_TIERS.pinned]: 0, [TRUST_TIERS.verified]: 0 };

const tradersByAddress = new Map(fixtures.traders.map((trader) => [trader.address.toLowerCase(), trader]));
const tradersByHandle = new Map(fixtures.traders.map((trader) => [trader.handle.toLowerCase(), trader]));
// Platform contracts (TOKEN_MECHANISM.md) become tracked wallets with fixed
// handles, so every acquisition, settlement and fee sweep is an ordinary tape
// row, and /api/treasury reports their holdings. Read-only balanceOf reads.
const platformConfig = parsePlatformContracts(process.env.PLATFORM_CONTRACTS);
const platform = {
  contracts: platformConfig.contracts,
  errors: platformConfig.errors,
  assets: watchAssets(platformConfig.contracts, process.env.WATCH_ASSETS),
  balances: new Map(), supply: null, asOfBlock: null, refreshedAt: null,
  probe: RPC_DISABLED ? "disabled" : "unprobed", error: null,
};
for (const entry of trackedEntries(platform.contracts)) { tradersByAddress.set(entry.address, entry); tradersByHandle.set(entry.handle, entry); }
for (const error of platform.errors) console.warn(`PLATFORM_CONTRACTS: ${error}`);
// Participants: wallets that signed a server-authored challenge (injected extension today, embedded
// email wallets once a provider is configured). Signature recovery needs the noble libraries; without
// them sign-in reports itself unavailable instead of crashing the server. Keys never touch this process.
const PUBLIC_ORIGIN = String(process.env.PUBLIC_ORIGIN || "").replace(/\/$/, "");
const PUBLIC_RPC_URL = process.env.PUBLIC_RPC_URL || null;
// Email wallets through Privy: the app id is public; the SDK bundle is served from this origin (/privy-wallet.js).
const PRIVY_APP_ID = /^[a-z0-9]{10,64}$/i.test(process.env.PRIVY_APP_ID || "") ? process.env.PRIVY_APP_ID : null;
if (process.env.PRIVY_APP_ID && !PRIVY_APP_ID) console.warn("PRIVY_APP_ID ignored: expected 10-64 alphanumeric characters");
let privyKey = null;
if (PRIVY_APP_ID) {
  try { privyKey = parseVerificationKey(process.env.PRIVY_VERIFICATION_KEY); } catch (error) { console.warn(`Privy disabled: PRIVY_VERIFICATION_KEY ${error.message}`); }
  if (privyKey && !PUBLIC_RPC_URL) { console.warn("Privy disabled: PUBLIC_RPC_URL is required so embedded wallets know Robinhood Chain's RPC"); privyKey = null; }
}
const PRIVY_ENABLED = Boolean(PRIVY_APP_ID && privyKey);
const runtimeDirectory = join(ROOT, "runtime");
// SQLite and the session secret are opened before the first state snapshot.
if (!process.env.PARTICIPANTS_PATH || !process.env.PLATFORM_SESSION_SECRET) {
  await mkdir(runtimeDirectory, { recursive: true, mode: 0o700 });
}
const PARTICIPANTS_PATH = process.env.PARTICIPANTS_PATH || join(runtimeDirectory, "participants.sqlite");
function sessionSecret() {
  if (process.env.PLATFORM_SESSION_SECRET) {
    if (Buffer.byteLength(process.env.PLATFORM_SESSION_SECRET) < 32) { console.error("refusing to start: PLATFORM_SESSION_SECRET must be at least 32 bytes (e.g. openssl rand -hex 32)"); process.exit(1); }
    return process.env.PLATFORM_SESSION_SECRET;
  }
  const file = join(runtimeDirectory, "session-secret");
  try {
    const stored = fsReadFileSync(file, "utf8").trim();
    if (stored.length >= 64) return stored;
    console.warn(`runtime/session-secret is ${stored.length} characters (need 64); replacing it, which signs every visitor out`);
  } catch {}
  const fresh = randomBytes(32).toString("hex");
  try { writeFileSync(file, fresh, { mode: 0o600 }); } catch (error) { console.warn(`session secret not persisted (${error.message}); sessions reset on restart`); }
  return fresh;
}
let recoverSigner = null, signInUnavailable = null;
try { ({ recoverPersonalSignAddress: recoverSigner } = await import("./eth-signature.mjs")); }
catch (error) { signInUnavailable = `signature library not installed (${String(error.message).split("\n")[0]})`; console.warn(`account sign-in unavailable: ${signInUnavailable}`); }
const participants = createParticipants({ path: PARTICIPANTS_PATH, secret: sessionSecret(), domain: "robinhoodtrenches", uri: "https://robinhoodtrenches/account",
  verifySignature: (message, signature) => { if (!recoverSigner) throw new Error("sign-in unavailable"); return recoverSigner(message, signature); } });
const accountLimiter = createLimiter({ capacity: 30, refillPerSecond: 0.5 });
const walletBalanceCache = new Map();
function parseCookies(request) { const out = {}; for (const part of String(request.headers.cookie || "").split(";")) { const i = part.indexOf("="); if (i > 0) out[part.slice(0, i).trim()] = part.slice(i + 1).trim(); } return out; }
function readJsonBody(request, maxBytes = 16_384) {
  return new Promise((resolvePromise, reject) => {
    const chunks = []; let size = 0;
    request.on("data", chunk => { size += chunk.length; if (size > maxBytes) { reject(Object.assign(new Error("body too large"), { status: 413 })); request.destroy(); return; } chunks.push(chunk); });
    request.on("end", () => { try { const parsed = chunks.length ? JSON.parse(Buffer.concat(chunks).toString("utf8")) : {}; resolvePromise(parsed && typeof parsed === "object" ? parsed : {}); } catch { reject(Object.assign(new Error("invalid JSON body"), { status: 400 })); } });
    request.on("error", reject);
  });
}
function requestOrigin(request) { if (PUBLIC_ORIGIN) return PUBLIC_ORIGIN; const proto = TRUST_PROXY && request.headers["x-forwarded-proto"] === "https" ? "https" : "http"; return `${proto}://${request.headers.host || "localhost"}`; }
function sessionCookie(value, maxAge, request) { return `rht_session=${value}; Path=/; HttpOnly; SameSite=Strict; Max-Age=${maxAge}${requestOrigin(request).startsWith("https") ? "; Secure" : ""}`; }
async function walletBalances(wallet) {
  const cached = walletBalanceCache.get(wallet), nowMs = Date.now();
  if (cached && nowMs - cached.at < 60_000) return cached.payload;
  if (RPC_DISABLED || !chainValidated) return { schema: "account-balances/v1", wallet, probe: "disabled", checked: 0, errors: 0, assets: [], as_of: Math.floor(nowMs / 1000), note: "Balance reads need a live, validated RPC." };
  const assets = new Map();
  const tokenAddress = platform.contracts.get("token");
  if (tokenAddress) assets.set(tokenAddress, { symbol: platform.metadata?.get(tokenAddress)?.symbol ?? "Platform token", kind: "platform", decimals: platform.metadata?.get(tokenAddress)?.decimals ?? 18 });
  for (const address of platform.assets || []) if (!assets.has(address)) assets.set(address, { symbol: platform.metadata?.get(address)?.symbol ?? `${address.slice(0, 6)}…${address.slice(-4)}`, kind: "watched", decimals: platform.metadata?.get(address)?.decimals ?? 18 });
  for (const issuer of officialStocks.values()) if (!assets.has(issuer.address)) assets.set(issuer.address, { symbol: issuer.symbol, name: issuer.name ?? null, kind: "stock", decimals: Number.isInteger(issuer.decimals) ? issuer.decimals : 18 });
  const list = [...assets], held = []; let errors = 0;
  for (let i = 0; i < list.length; i += 60) {
    const chunk = list.slice(i, i + 60);
    let results;
    try { results = await rpcBatch(chunk.map(([address]) => ({ method: "eth_call", params: [{ to: address, data: `0x70a08231${wallet.slice(2).padStart(64, "0")}` }, "latest"] })), RPC_HTTP_URL, { allowPartial: true, optional: true }); }
    catch { errors += chunk.length; continue; }
    chunk.forEach(([address, meta], j) => { const raw = results?.[j]; if (typeof raw !== "string" || !/^0x[0-9a-f]*$/i.test(raw)) { errors++; return; } const balance = decimalAmount(raw, meta.decimals); if (balance > 0) held.push({ token: address, symbol: meta.symbol, name: meta.name ?? null, kind: meta.kind, balance }); });
  }
  const payload = { schema: "account-balances/v1", wallet, probe: "live", checked: list.length, errors, assets: held.sort((a, b) => a.kind.localeCompare(b.kind) || b.balance - a.balance), as_of: Math.floor(nowMs / 1000),
    note: "Read-only balanceOf at the head block for the platform token, watched assets and every official stock token. Amounts, not a valuation." };
  walletBalanceCache.set(wallet, { at: nowMs, payload });
  if (walletBalanceCache.size > 1000) walletBalanceCache.delete(walletBalanceCache.keys().next().value);
  return payload;
}
async function handleAccount(url, request, response) {
  const path = url.pathname;
  if (!path.startsWith("/api/account/")) return false;
  const client = accountLimiter.take(clientKey(request));
  if (!client.ok) { jsonResponse(response, { error: "rate limited", retry_after_seconds: client.retryAfterSeconds }, 429, request); return true; }
  const origin = requestOrigin(request), domain = new URL(origin).host, uri = `${origin}/account`;
  const session = () => participants.resolve(parseCookies(request).rht_session);
  try {
    if (path === "/api/account/config" && request.method === "GET") {
      jsonResponse(response, { schema: "account/v1", chain: { chain_id: 4663, name: "Robinhood Chain", rpc_url: PUBLIC_RPC_URL, explorer: "https://robinhoodchain.blockscout.com" },
        sign_in: recoverSigner ? "available" : "unavailable", sign_in_note: recoverSigner ? "You sign a message this server wrote. It proves you control the wallet and can never move funds." : signInUnavailable,
        email_wallets: PRIVY_ENABLED ? { enabled: true, provider: "privy", app_id: PRIVY_APP_ID, script: "/account-privy.js", note: "Log in with your email, a social account or a wallet; Privy creates a wallet only you control." }
          : { enabled: false, provider: null, note: "Email wallet sign-up opens when a wallet provider is configured." },
        platform_token: platform.contracts.get("token") ?? null, participants: participants.stats(), domain }, 200, request);
      return true;
    }
    if ((path === "/api/account/challenge" || path === "/api/account/verify") && request.method === "POST") {
      if (!recoverSigner) { jsonResponse(response, { error: `sign-in unavailable: ${signInUnavailable}` }, 503, request); return true; }
      const body = await readJsonBody(request);
      if (path === "/api/account/challenge") { const c = participants.challenge(body.address, { domain, uri }); jsonResponse(response, c.ok ? { nonce: c.nonce, message: c.message, expires_at: c.expires_at } : { error: c.error }, c.ok ? 200 : 400, request); return true; }
      // A signed challenge proves an injected wallet only; method, provider and email are never taken from the client.
      const result = await participants.verify({ address: body.address, signature: body.signature, nonce: body.nonce, method: "injected" });
      if (!result.ok) { jsonResponse(response, { error: result.error }, result.status, request); return true; }
      response.setHeader("set-cookie", sessionCookie(result.session, participants.sessionTtlSeconds, request));
      jsonResponse(response, { participant: result.participant }, 200, request); return true;
    }
    if (path === "/api/account/privy" && request.method === "POST") {
      if (!PRIVY_ENABLED) { jsonResponse(response, { error: "Privy sign-in is not configured" }, 503, request); return true; }
      const body = await readJsonBody(request);
      const verified = verifyPrivyIdentityToken(body.identity_token, { appId: PRIVY_APP_ID, key: privyKey });
      if (!verified.ok) { jsonResponse(response, { error: verified.error }, verified.status, request); return true; }
      // The wallet the page names must be one the token vouches for; otherwise the embedded wallet, then any wallet.
      const wanted = typeof body.address === "string" ? body.address.toLowerCase() : null;
      const wallet = wanted ? verified.wallets.find(w => w.address === wanted) : (verified.wallets.find(w => w.embedded) ?? verified.wallets[0]);
      if (!wallet) { jsonResponse(response, { error: wanted ? "that wallet is not linked to this Privy user" : "this Privy user has no Ethereum wallet yet" }, 400, request); return true; }
      const result = participants.admit({ address: wallet.address, method: "privy", provider: "privy", email: verified.email, providerUserId: verified.user_id });
      if (!result.ok) { jsonResponse(response, { error: result.error }, result.status, request); return true; }
      response.setHeader("set-cookie", sessionCookie(result.session, participants.sessionTtlSeconds, request));
      jsonResponse(response, { participant: result.participant, wallet: { address: wallet.address, embedded: wallet.embedded } }, 200, request); return true;
    }
    if (path === "/api/account/me" && request.method === "GET") { const me = session(); jsonResponse(response, me ? { participant: me } : { error: "not signed in" }, me ? 200 : 401, request); return true; }
    if (path === "/api/account/logout" && request.method === "POST") { participants.revoke(parseCookies(request).rht_session); response.setHeader("set-cookie", sessionCookie("", 0, request)); jsonResponse(response, { ok: true }, 200, request); return true; }
    if (path === "/api/account/balances" && request.method === "GET") { const me = session(); if (!me) { jsonResponse(response, { error: "not signed in" }, 401, request); return true; } jsonResponse(response, await walletBalances(me.wallet), 200, request); return true; }
    jsonResponse(response, { error: "not found" }, 404, request); return true;
  } catch (error) { jsonResponse(response, { error: error.message }, error.status || 500, request); return true; }
}
const PLATFORM_REFRESH_MS = Math.max(5_000, Number(process.env.PLATFORM_REFRESH_MS || 30_000));
const tokenMetadata = new Map();
const priceBook = new Map();
const sockets = new Set();
const MAX_WEBSOCKETS = Math.max(1, Number(process.env.MAX_WEBSOCKETS || 500));

const indexer = {
  chainId: EXPECTED_CHAIN_ID,
  endpoint: shortEndpoint(RPC_HTTP_URL),
  lastError: RPC_DISABLED ? "RPC disabled by configuration" : null,
  lastBlock: null,
  lastHash: null,
  lastHeadAt: null,
  liveTape: [],
  largeTape: [],
  mode: RPC_DISABLED ? "offline" : "connecting",
  startedAt: Date.now(),
  transport: RPC_DISABLED ? "fixture" : (RPC_WS_URL ? "websocket" : "http polling"),
  ingest: RPC_DISABLED ? "fixture" : (LOG_STREAM && RPC_WS_URL ? "connecting" : "http-sampler"),
};

// Coverage bookkeeping. `headsSeen` counts blocks the chain produced while we
// watched; `blocksIndexed` counts blocks whose logs we actually pulled. The
// ratio is published so no surface can imply complete coverage.
const sampler = {
  headsSeen: 0,
  blocksIndexed: 0,
  blocksFailed: 0,
  rateLimited: 0,
  reorgs: 0,
  truncatedBlocks: 0,
  unresolvedTokens: 0,
  tradesIndexed: 0,
  tradesPriced: 0,
  metadataCalls: 0,
  metadataRetries: 0,
  metadataTokens: 0,
  tradesSeen: 0,
  logsReceived: 0,
  logsRemoved: 0,
  streamBlocks: 0,
  pendingMetadata: 0,
  backfilledBlocks: 0,
  headTrackedBlocks: 0,
  v4Swaps: 0,
  v4Unmatched: 0,
  v4Unscaled: 0,
  v4Native: 0,
  v2Swaps: 0,
  v2Unmatched: 0,
  v2Unscaled: 0,
  v3Swaps: 0,
  v3Unmatched: 0,
  v3Unscaled: 0,
  nettedLegs: 0,
  cyclicRoutes: 0,
  streamDrops: 0,
  logsDropped: 0,
  fillsDropped: 0,
  symbolContractsDropped: 0,
  pricedBy: { anchor: 0, direct: 0, derived: 0 },
  lastIndexedBlock: null,
  pendingBlock: null,
  pendingTimestamp: null,
  running: false,
};

const limiter = { intervalMs: MIN_RPC_INTERVAL_MS, nextAt: 0, failures: 0, pausedUntil: 0, lastPauseReason: null };

// Logs arrive per-block but out of any block boundary, so they are buffered by
// block number and flushed when the stream moves past that block.
const logBuffer = new Map();
const headTimestamps = new Map();
const headHeaders = new Map();
const metadataQueue = new Set();
// V4 pools proven to hold the native currency (an observed wrap of a swap
// delta). A pool's currencies never change, so the proof is permanent for
// this process; a restart relearns it from the replayed window.
const nativePools = new Set();
let pendingFills = [];
let fillFlushTimer = null;
let logFlushTimer = null;
let metadataRunning = false;
let metadataDebounce = null;
const METADATA_DEBOUNCE_MS = Math.max(0, Number(process.env.METADATA_DEBOUNCE_MS || 300));
let headTrackerRunning = false;
let streamBlock = null;
let observedHead = null;
// A dropped socket loses every log emitted while it was down. The stream alone
// cannot reveal that -- a block with no matching log looks identical to a block
// that was missed -- so the disconnect boundary is recorded explicitly and the
// range is backfilled over HTTP on resume.
let gapStart = null;
let bootCursorBlock = null;
const unrecoveredGaps = [];

let rpcId = 0;
let reconnectTimer;
let pollTimer;
let upstreamSocket;
let persistTimer;
let stopping = false;
const shutdownController = new AbortController();

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

function hexNumber(value) {
  if (value === null || value === undefined) return null;
  const parsed = Number.parseInt(value, 16);
  return Number.isFinite(parsed) ? parsed : null;
}

function shortAddress(address) {
  return `${address.slice(0, 6)}…${address.slice(-4)}`;
}

function shortEndpoint(url) {
  try { return new URL(url).hostname; } catch { return "configured RPC"; }
}

function isRateLimit(error) {
  return error?.rateLimited === true;
}

// One shared budget for every HTTP RPC call. Rate-limit responses widen the
// spacing; sustained success narrows it back toward the configured floor.
async function takeSlot({ optional = false } = {}) {
  if (stopping) throw new Error("RPC stopped during shutdown");
  const now = Date.now();
  // Visitor-triggered reads (balances) never queue behind a long ingestion backlog.
  if (optional && limiter.nextAt - now > OPTIONAL_RPC_MAX_WAIT_MS) throw Object.assign(new Error("RPC budget busy; retry shortly"), { status: 503 });
  // Circuit breaker: after repeated failures every caller waits out the cooldown together.
  if (limiter.pausedUntil > now) {
    if (optional) throw Object.assign(new Error("RPC provider cooling down after repeated failures"), { status: 503 });
    await waitForRpcBudget(limiter.pausedUntil - now, shutdownController.signal);
  }
  const waitFor = Math.max(0, limiter.nextAt - now);
  limiter.nextAt = Math.max(now, limiter.nextAt) + limiter.intervalMs;
  if (waitFor > 0) await waitForRpcBudget(waitFor, shutdownController.signal);
  if (stopping) throw new Error("RPC stopped during shutdown");
}

const OPTIONAL_RPC_MAX_WAIT_MS = 5_000;
// 403 (refused/banned), 5xx and timeouts slow us down like a 429 does; five in a
// row pause every RPC caller for 15 s, doubling to 5 min, until one succeeds.
function noteRpcFailure(error) {
  widenBudget();
  limiter.failures = (limiter.failures ?? 0) + 1;
  if (limiter.failures >= 5) {
    limiter.pausedUntil = Date.now() + Math.min(300_000, 15_000 * 2 ** Math.min(5, limiter.failures - 5));
    limiter.lastPauseReason = String(error?.message || error).slice(0, 120);
  }
}
function noteRpcSuccess() { limiter.failures = 0; limiter.pausedUntil = 0; }
function isBackoffStatus(status) { return status === 403 || status >= 500; }

function widenBudget() {
  limiter.intervalMs = Math.min(MAX_RPC_INTERVAL_MS, Math.round(limiter.intervalMs * 2));
}

function narrowBudget() {
  limiter.intervalMs = Math.max(MIN_RPC_INTERVAL_MS, Math.round(limiter.intervalMs * 0.85));
}

// Verification re-checked eth_chainId for every block; the answer cannot change
// under a running endpoint, so it is re-read at most once a minute.
const chainIdCache = new Map();
async function cachedChainId(endpoint) {
  const hit = chainIdCache.get(endpoint);
  if (hit && Date.now() - hit.at < 60_000) return hit.value;
  const value = await rpc("eth_chainId", [], endpoint);
  chainIdCache.set(endpoint, { at: Date.now(), value });
  return value;
}

async function rpc(method, params = [], endpoint = RPC_HTTP_URL) {
  await takeSlot();
  const controller = new AbortController();
  const timeout = setTimeout(() => controller.abort(), 12_000);
  try {
    const response = await fetch(endpoint, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ jsonrpc: "2.0", id: ++rpcId, method, params }),
      signal: AbortSignal.any([controller.signal, shutdownController.signal]),
    });
    if (response.status === 429) {
      const error = new Error("RPC rate limited (HTTP 429)");
      error.rateLimited = true;
      throw error;
    }
    if (!response.ok) { const error = new Error(`RPC HTTP ${response.status}`); if (isBackoffStatus(response.status)) noteRpcFailure(error); throw error; }
    const payload = await response.json();
    if (payload.error) {
      const error = new Error(payload.error.message || `RPC error ${payload.error.code}`);
      error.rateLimited = payload.error.code === -32005 || /rate|limit|too many/i.test(error.message);
      throw error;
    }
    narrowBudget(); noteRpcSuccess();
    return payload.result;
  } catch (error) {
    if (error?.name === "AbortError" || error?.name === "TimeoutError" || error?.cause?.code === "ECONNRESET" || error?.cause?.code === "ECONNREFUSED" || /fetch failed/i.test(error?.message)) {
      if (!stopping) noteRpcFailure(error);
    }
    throw error;
  } finally {
    clearTimeout(timeout);
  }
}

// The endpoint answers JSON-RPC batches, so a token's symbol/name/decimals
// cost one slot of the shared budget instead of three.
async function rpcBatch(calls, endpoint = RPC_HTTP_URL, { allowPartial = false, optional = false } = {}) {
  if (!calls.length) return [];
  await takeSlot({ optional });
  const controller = new AbortController();
  const timeout = setTimeout(() => controller.abort(), 12_000);
  try {
    const requests = calls.map(call => ({ jsonrpc: "2.0", id: ++rpcId, method: call.method, params: call.params ?? [] }));
    const response = await fetch(endpoint, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(requests),
      signal: AbortSignal.any([controller.signal, shutdownController.signal]),
    });
    if (response.status === 429) {
      const error = new Error("RPC rate limited (HTTP 429)");
      error.rateLimited = true;
      throw error;
    }
    if (!response.ok) { const error = new Error(`RPC HTTP ${response.status}`); if (isBackoffStatus(response.status)) noteRpcFailure(error); throw error; }
    const payload = await response.json();
    if (!Array.isArray(payload)) throw new Error("RPC batch returned a non-array response");
    narrowBudget(); noteRpcSuccess();
    const byId = new Map(payload.map((entry) => [entry.id, entry]));
    const ids = requests.map(entry => entry.id);
    if (byId.size !== requests.length || ids.some(id => !byId.has(id))) throw new Error("incomplete RPC batch response");
    // A per-item error is a failed read, not an empty result: swallowing it
    // once turned a rejected eth_getLogs into "block indexed, zero trades".
    const failed = payload.find((entry) => entry.error);
    if (failed && !allowPartial) {
      const error = new Error(failed.error.message || `RPC error ${failed.error.code}`);
      error.rateLimited = failed.error.code === -32005 || /rate|limit|too many/i.test(error.message);
      throw error;
    }
    return ids.map((id) => {
      const entry = byId.get(id);
      if (!entry.error) return entry.result ?? null;
      const error = new Error(entry.error.message || `RPC error ${entry.error.code}`);
      error.rateLimited = entry.error.code === -32005 || /rate|limit|too many/i.test(error.message);
      return error;
    });
  } finally {
    clearTimeout(timeout);
  }
}

function decodeAbiString(hex) {
  if (!hex || hex === "0x") return null;
  try {
    const bytes = Buffer.from(hex.slice(2), "hex");
    if (bytes.length === 32) return bytes.toString("utf8").replace(/\0+$/g, "").trim() || null;
    if (bytes.length < 64) return null;
    const offset = Number(BigInt(`0x${bytes.subarray(0, 32).toString("hex") || "0"}`));
    const length = Number(BigInt(`0x${bytes.subarray(offset, offset + 32).toString("hex") || "0"}`));
    return bytes.subarray(offset + 32, offset + 32 + length).toString("utf8").replace(/\0/g, "").trim() || null;
  } catch {
    return null;
  }
}

// Placeholder metadata keeps a row renderable without pretending we know the
// symbol or the decimal scale. `resolved: false` propagates to the client.
function placeholderMetadata(address) {
  return { decimals: null, name: null, symbol: shortAddress(address), issuer: false, resolved: false };
}

// Caches are bounded by insertion order. Token metadata and the symbol registry
// previously grew without limit, which is fine for a demo run and a slow leak in
// anything longer.
const MAX_TOKEN_METADATA = Math.max(100, Number(process.env.MAX_TOKEN_METADATA || 20_000));
const MAX_SYMBOL_KEYS = Math.max(100, Number(process.env.MAX_SYMBOL_KEYS || 20_000));
const MAX_PRICE_BOOK = Math.max(100, Number(process.env.MAX_PRICE_BOOK || 4_000));

function evictOldest(map, limit) {
  while (map.size > limit) {
    const oldest = map.keys().next().value;
    if (oldest === undefined) return;
    map.delete(oldest);
  }
}

function rememberMetadata(token, metadata) {
  tokenMetadata.set(token, metadata);
  evictOldest(tokenMetadata, MAX_TOKEN_METADATA);
}

// One request covers every unknown token in the block rather than one request
// per token: the per-block budget is what caps sampling coverage, so a round
// trip saved here is coverage gained.
async function resolveTokenMetadataBatch(addresses, header = null, endpoint = RPC_HTTP_URL) {
  const tag = header?.number ?? "latest";
  if (!addresses.length) return new Map();
  let results;
  try {
    results = await rpcBatch(addresses.flatMap((address) => [
      { method: "eth_call", params: [{ to: address, data: "0x95d89b41" }, tag] },
      { method: "eth_call", params: [{ to: address, data: "0x06fdde03" }, tag] },
      { method: "eth_call", params: [{ to: address, data: "0x313ce567" }, tag] },
    ]), endpoint, { allowPartial: true });
  } catch (error) {
    if (isRateLimit(error)) throw error;
    return new Map(addresses.map((address) => [address, placeholderMetadata(address)]));
  }
  return new Map(addresses.map((address, index) => [
    address,
    { ...buildTokenMetadata(address, ...results.slice(index * 3, index * 3 + 3).map(value => value instanceof Error ? null : value)), observed_block: header ? hexNumber(header.number) : null, observed_hash: header?.hash ?? null,
      // A rate-limited or timed-out item is a failed read, not a non-token: retry it soon, not in 5,000 blocks.
      ...(results.slice(index * 3, index * 3 + 3).some(value => value instanceof Error && (value.rateLimited || /timeout|timed out|temporar|busy|unavailable/i.test(value.message))) ? { transient: true } : {}) },
  ]));
}

function buildTokenMetadata(address, symbolHex, nameHex, decimalsHex) {
  const decimals = decimalsHex ? hexNumber(decimalsHex) : null;
  if (decimals === null || decimals > 36) return placeholderMetadata(address);
  // The issuer check runs on the raw name so a marker cannot be hidden or
  // faked by the sanitiser, but only sanitised text is ever published.
  const rawName = decodeAbiString(nameHex);
  const rawSymbol = decodeAbiString(symbolHex);
  return {
    decimals,
    name: displayText(rawName, 64),
    symbol: displayText(rawSymbol) || shortAddress(address),
    issuer: Boolean(rawName && rawName.includes(ISSUER_NAME_MARKER)),
    resolved: true,
  };
}

// A sampled fraction only means something when blocks are being skipped. On the
// push path every matching log arrives, and a block absent from the tape simply
// held no qualifying swap -- reporting that as "74% coverage" would understate
// the ingest, so the metric is withheld instead.
// Only the HTTP sampler samples; the log subscription receives every matching
// log, so nothing about that path is a sample.
// Complete only while the subscription is live AND no gap went unrecovered. A
// single dropped second makes "exhaustive" untrue, and saying so is the whole
// point of publishing the field.
function exhaustiveIngest() {
  return false; // A subscription has no per-block end marker; only complete HTTP fetches establish coverage.
}

// Provider delivery and projection fidelity are separate claims. Receiving
// every subscribed log does not mean every DEX is covered, every token was
// decoded, or every candidate survived an admission cap.
function losslessProjection() {
  return exhaustiveIngest()
    && sampler.logsDropped === 0
    && sampler.fillsDropped === 0
    && sampler.truncatedBlocks === 0
    && sampler.unresolvedTokens === 0;
}

const MAX_GAP_RECORDS = 200;

function recordGap(gap) {
  unrecoveredGaps.push(gap);
  try { captureStore?.recordGap(gap.from, gap.to, String(gap.reason)); } catch (error) { captureError = error.message; }
  // Collapse the oldest two records rather than growing without bound; the
  // block total stays correct because the merged span is preserved.
  while (unrecoveredGaps.length > MAX_GAP_RECORDS) {
    const [first, second] = unrecoveredGaps.splice(0, 2);
    unrecoveredGaps.unshift({
      from: Math.min(first.from, second.from),
      to: Math.max(first.to, second.to),
      reason: "merged older gaps",
    });
  }
}

function unrecoveredBlockCount() {
  return unrecoveredGaps.reduce((total, gap) => total + (gap.to - gap.from + 1), 0);
}

// Replays a range the stream missed. The public node keeps only ~100-200 blocks
// outside archive, so anything older than that is unrecoverable and is recorded
// as a permanent hole rather than quietly ignored.
async function backfillGap(from, to) {
  if (to < from) return;
  // Without an archive endpoint only the public node's recent window can be re-read; say so.
  recordGap({ from, to, reason: HISTORY_ARCHIVE ? "subscription interruption; awaiting confirmed HTTP backfill"
    : "subscription interruption; recoverable only while inside the public node's recent window (no archive RPC)" });
  if (history.from === null || from < history.from) history.from = from;
  try { captureStore?.setMetadata("history_start", String(history.from)); } catch (error) { captureError = error.message; }
  broadcastStatus();
}

function coverage() {
  // HTTP history and live heads span different ranges. Their count ratio is
  // not a coverage percentage; the durable range ledger owns completeness.
  return null;
}


function rememberAccounting(fill) {
  accountingRows.set(fill.id, fill);
  accountingRevision += 1;
  // Evict in large steps: the sort below runs once per 5,000 inserts, not per 500.
  if (accountingRows.size > MAX_ACCOUNTING_FILLS + 5_000) {
    const retained = [...accountingRows.values()].sort((a, b) => b.block - a.block || b.ts - a.ts).slice(0, MAX_ACCOUNTING_FILLS);
    accountingRows.clear();
    for (const row of retained) accountingRows.set(row.id, row);
  }
}

function accountingPayload() {
  return accountingProjection.read({fills:accountingRows.values(),revision:accountingRevision,
    watermarks:finality.watermarks,now:Math.floor(Date.now()/1000),maxFills:MAX_ACCOUNTING_FILLS});
}

function refreshHistoryCoverage() {
  if (!captureStore || history.from === null || history.to === null || history.to < history.from) return;
  if (Date.now() - historyRefreshAt < 15_000) return;
  historyRefreshAt = Date.now();
  history.next_missing = captureStore.nextMissingRange(history.from, history.to);
  history.next_unprojected = captureStore.nextMissingRange(history.from, history.to, { requireProjection: true });
}

function currentCoverage(capture) {
  refreshHistoryCoverage();
  return coverageDimensions({ capture, history, registry: poolRegistry.stats(), prices: [...priceBook.values()], head: indexer.lastBlock, ttl: PRICE_TTL_BLOCKS, snapshot: marketSnapshot, accounting: accountingPayload().coverage, demo: DEMO_MODE });
}

const MAX_REORG_SEARCH_BLOCKS = Math.max(1, Number(process.env.MAX_REORG_SEARCH_BLOCKS || 64));
async function findForkPoint(fromHeight) {
  const fork = await findStoredForkPoint({
    stored: captureStore.canonicalBlocksAtOrBelow(fromHeight, MAX_REORG_SEARCH_BLOCKS),
    readChainHash: async number => (await rpc("eth_getBlockByNumber", [`0x${number.toString(16)}`, false], HISTORY_RPC_URL))?.hash ?? null,
  });
  return { ...fork, orphan_from: fork.orphan_from ?? fromHeight };
}

async function historyTick() {
  if (history.running || stopping || RPC_DISABLED || !captureStore) return;
  history.running = true;
  try {
    if (capturePaused()) return;
    const selected = await readBlockSnapshot((method, params) => rpc(method, params, HISTORY_RPC_URL), async () => null, HISTORY_POLICY);
    history.to = selected.snapshot.block_number;
    if (history.from === null) {
      const saved = captureStore.getMetadata("history_start");
      history.from = saved === null ? history.to : Number(saved);
    }
    if (!Number.isSafeInteger(history.from) || history.from < 0) throw new Error("HISTORY_START_BLOCK must be a nonnegative integer");
    captureStore.setMetadata("history_start", String(history.from));
    captureStore.setMetadata("history_target", JSON.stringify(selected.snapshot));
    await reorgPending;
    // Check the newest durable boundary on every pass. A changed hash schedules
    // rollback before any missing-range decisions use the old branch.
    const cursor = captureStore.cursor();
    if (cursor) {
      const canonical = await rpc("eth_getBlockByNumber", [`0x${cursor.number.toString(16)}`, false], HISTORY_RPC_URL);
      if (!canonical?.hash) throw new Error("cannot check durable history boundary");
      if (canonical.hash.toLowerCase() !== cursor.hash.toLowerCase()) {
        // Walk stored canonical blocks back to the newest one the chain still
        // agrees with and orphan only above it. Orphaning the whole tracked
        // range froze the loop on a large capture and made history permanently
        // non-canonical after a one-block reorg. Raw orphaned evidence remains.
        const fork = await findForkPoint(cursor.number);
        history.last_fork = { detected_at: Math.floor(Date.now() / 1000), ...fork };
        rollbackCanonicalFrom(fork.orphan_from);
        await reorgPending;
      }
    }
    await captureWriter?.drain();
    const retainedFrom = CAPTURE_RETENTION_BLOCKS > 0 ? Math.max(history.from, (captureStore.cursor()?.number ?? history.to) - CAPTURE_RETENTION_BLOCKS) : history.from;
    const effectiveFrom = HISTORY_ARCHIVE || HISTORY_START_BLOCK !== null ? retainedFrom : Math.max(retainedFrom, history.to - Math.min(MAX_BACKFILL_BLOCKS, 20) + 1);
    history.archive_configured = HISTORY_ARCHIVE;
    history.older_gaps_require_archive = effectiveFrom > retainedFrom;
    history.scan_from = effectiveFrom;
    history.pruned_before = retainedFrom > history.from ? retainedFrom : null;
    let range = captureStore.nextMissingRange(effectiveFrom, history.to, { limit: HISTORY_BATCH_BLOCKS });
    if (!range) range = captureStore.nextMissingRange(effectiveFrom, history.to, { limit: HISTORY_BATCH_BLOCKS, requireProjection: true });
    history.next_missing = range;
    if (range) for (let number = range.from; number <= range.to && !stopping && !capturePaused(); number += 1) {
      try {
        const fetched = await fetchBlockLogs(number, null, HISTORY_RPC_URL);
        await indexFetchedBlock(number, fetched, HISTORY_RPC_URL);
        await captureWriter?.drain();
        history.scanned += 1;
        sampler.backfilledBlocks += 1;
      } catch (error) {
        recordGap({ from: number, to: number, reason: error.message });
        throw error;
      }
    }
    history.error = null;
    historyRefreshAt = 0;
    refreshHistoryCoverage();
  } catch (error) {
    history.error = error.message;
  } finally {
    history.running = false;
    if (!stopping) historyTimer = setTimeout(historyTick, HISTORY_POLL_MS);
  }
}

function statusPayload() {
  const now = Date.now();
  const memory = process.memoryUsage();
  const lagSeconds = indexer.lastHeadAt ? Math.max(0, (now - indexer.lastHeadAt) / 1_000) : null;
  const headLive = indexer.mode === "live" || indexer.mode === "polling";
  const ratio = coverage();
  const attribution = indexer.liveTape.reduce((counts, fill) => {
    const key = fill.wallet_source || "unknown";
    counts[key] = (counts[key] || 0) + 1;
    if (fill.tracked) counts.tracked = (counts.tracked || 0) + 1;
    return counts;
  }, { tracked: 0 });
  const capture = captureStore ? { ...captureStats(), writer: captureWriter ? captureWriter.stats() : null, storage: captureStorage?.snapshot() } : {
    backend: "disabled",
    error: captureError,
    retention_blocks: 0,
    canonical_blocks: 0,
    orphaned_blocks: 0,
    canonical_events: 0,
    canonical_fills: 0,
    oldest_block: null,
    newest_block: null,
  };
  return {
    ...(DEMO_MODE ? fixtures.status : {}),
    wallets: DEMO_MODE ? fixtures.status.wallets : new Set(indexer.liveTape.map(fill => fill.wallet).filter(Boolean)).size,
    confirmed_wallets: accountingPayload().traders.length,
    runtime_memory: {rss_bytes:memory.rss,heap_used_bytes:memory.heapUsed,external_bytes:memory.external,
      accounting_fills:accountingRows.size,accounting_projection:accountingProjection.stats()},
    http: { websockets: sockets.size, max_websockets: MAX_WEBSOCKETS, api_cache: apiCache.stats(), static_cache_entries: staticCache.size(), errors: { ...httpErrors } },
    reference_tape_available: !DEMO_MODE,
    live_activity: summarizeLiveActivity(indexer.liveTape, { nowSeconds: Math.floor(now/1000), retainedLimit: MAX_TAPE }),
    processing: { ...processing, lag_blocks: processing.last_block === null ? null : Math.max(0, indexer.lastBlock - processing.last_block), lag_seconds: processing.last_ts === null ? null : Math.max(0, now/1000 - processing.last_ts), last_error: processing.last_error || processing.verification_error || processing.metadata_error },
    coverage_dimensions: currentCoverage(capture),
    history: { ...history },
    pool_registry: poolRegistry.stats(),
    market_snapshot: marketSnapshot,
    ok: headLive && lagSeconds !== null && lagSeconds < 15 && processing.last_ts !== null && now/1000 - processing.last_ts < 30 && !processing.last_error,
    chain: "robinhood",
    chain_id: indexer.chainId,
    source: indexer.transport,
    lag_seconds: lagSeconds,
    last_block: indexer.lastBlock,
    uptime: Math.floor((now - indexer.startedAt) / 1_000),
    server_ts: Math.floor(now / 1_000),
    snapshot_ts: DEMO_MODE ? fixtures.status.server_ts : null,
    last_ts: indexer.lastHeadAt ? Math.floor(indexer.lastHeadAt / 1_000) : null,
    live_transfers: indexer.liveTape.length,
    mode: indexer.mode,
    endpoint: indexer.endpoint,
    error: indexer.lastError,
    sampling: {
      ingest: indexer.ingest,
      logs_received: sampler.logsReceived,
      logs_dropped: sampler.logsDropped,
      logs_removed: sampler.logsRemoved,
      stream_blocks: sampler.streamBlocks,
      trades_seen: sampler.tradesSeen,
      pending_metadata: metadataQueue.size,
      stream_drops: sampler.streamDrops,
      log_resubscribe_attempts: sampler.logResubscribeAttempts ?? 0,
      fills_dropped: sampler.fillsDropped,
      symbol_contracts_dropped: sampler.symbolContractsDropped,
      head_tracked_blocks: sampler.headTrackedBlocks,
      // How far behind the chain head the provider delivers the log stream.
      stream_lag_blocks: streamBlock === null || indexer.lastBlock === null
        ? null
        : Math.max(0, indexer.lastBlock - streamBlock),
      backfilled_blocks: sampler.backfilledBlocks,
      unrecovered_gaps: unrecoveredGaps.length,
      unrecovered_blocks: unrecoveredBlockCount(),
      blocks_seen: sampler.headsSeen,
      blocks_indexed: sampler.blocksIndexed,
      blocks_with_trades: sampler.streamBlocks || sampler.blocksIndexed,
      blocks_failed: sampler.blocksFailed,
      coverage: ratio,
      interval_ms: limiter.intervalMs,
      rpc_consecutive_failures: limiter.failures,
      rpc_paused_until: limiter.pausedUntil > Date.now() ? Math.floor(limiter.pausedUntil / 1000) : null,
      rpc_pause_reason: limiter.pausedUntil > Date.now() ? limiter.lastPauseReason : null,
      upstream_silences: sampler.upstreamSilences ?? 0,
      removed_logs_coalesced: sampler.removedLogsCoalesced ?? 0,
      stream_hash_mismatches: sampler.streamHashMismatches ?? 0,
      already_processed_skips: sampler.alreadyProcessedSkips ?? 0,
      rate_limited: sampler.rateLimited,
      reorgs: sampler.reorgs,
      truncated_blocks: sampler.truncatedBlocks,
      // Per-Swap-log pairing (V2, concentrated V3 and V4). Unmatched: swaps whose deltas nothing
      // in the transaction explained; unscaled: explained, but a token's
      // decimals were unknown. Both produced no row, and this is the only
      // place that says so. Netted legs share one settlement transfer; cyclic
      // routes returned to their own currency and are not trades.
      v4_swaps: sampler.v4Swaps,
      v4_swaps_unmatched: sampler.v4Unmatched,
      v4_swaps_unscaled: sampler.v4Unscaled,
      v4_native_legs: sampler.v4Native,
      v4_native_pools: nativePools.size,
      v2_swaps: sampler.v2Swaps,
      v2_swaps_unmatched: sampler.v2Unmatched,
      v2_swaps_unscaled: sampler.v2Unscaled,
      v3_swaps: sampler.v3Swaps,
      v3_swaps_unmatched: sampler.v3Unmatched,
      v3_swaps_unscaled: sampler.v3Unscaled,
      netted_legs: sampler.nettedLegs,
      cyclic_routes: sampler.cyclicRoutes,
      unresolved_tokens: sampler.unresolvedTokens,
      metadata_calls: sampler.metadataCalls,
      metadata_tokens: sampler.metadataTokens,
      metadata_retries: sampler.metadataRetries,
      exhaustive: exhaustiveIngest(),
      provider_complete: exhaustiveIngest(),
      lossless_projection: losslessProjection(),
      scope: "chain-wide logs matching ERC-20 Transfer and the configured V2/V3/V4 Swap signatures",
      note: exhaustiveIngest()
        ? losslessProjection()
          ? "every subscribed matching log was received and every decoded candidate was retained"
          : "every subscribed matching log was received, but decoder/admission counters report projection loss"
        : unrecoveredGaps.length
          ? `a dropped subscription lost ${unrecoveredBlockCount()} block(s) that could not be replayed`
          : "free public RPC: blocks are sampled, not exhaustively indexed",
    },
    pricing: {
      anchors: [...TRUSTED_ANCHORS.values()],
      valuation_unit: "estimated USD",
      anchor_assumption: "Configured stablecoin anchors are valued at 1 USD; fiat parity is not independently measured",
      priced_tokens: priceBook.size,
      trades_indexed: sampler.tradesIndexed,
      trades_priced: sampler.tradesPriced,
      priced_by: { ...sampler.pricedBy },
      price_ttl_blocks: PRICE_TTL_BLOCKS,
      max_price_hops: MAX_PRICE_HOPS,
      note: "anchor = an allowlisted chain-specific stablecoin contract moved in this leg; direct = quoted against a token priced straight from one; derived = quoted through a further inference",
    },
    large_trades: {
      floor_usd: LARGE_TRADE_USD,
      retained: indexer.largeTape.length,
      oldest_ts: (() => {
        const timestamps = indexer.largeTape.map((fill) => Number(fill.ts)).filter(Number.isFinite);
        return timestamps.length ? Math.min(...timestamps) : null;
      })(),
    },
    analytics: {
      live: analyticsReady(),
      since: analytics.since,
      tokens_tracked: analytics.tokens.size,
      // These need history the indexer does not hold; they are null in every
      // live row rather than approximated from the observation window.
      unavailable: ["liquidity", "change24", "volume24", "pool_age"],
      note: analyticsReady()
        ? "rebuilt from observed trades since this indexer started"
        : "captured snapshot; no trades observed yet",
    },
    symbols: {
      tracked: symbolRegistry.size,
      collisions: symbolCollisions(),
    },
    attribution: {
      ...attribution,
      total: indexer.liveTape.length,
      note: "tx-sender is transaction metadata; leg-counterparty and tx-principal are inferred actors, not authenticated wallet owners",
    },
    capture,
    capabilities: finality.capabilities ? {
      safe_tag: finality.capabilities.safe_tag,
      finalized_tag: finality.capabilities.finalized_tag,
      logs_by_block_hash: finality.capabilities.logs_by_block_hash,
      probed_at: finality.capabilities.probed_at,
    } : null,
    finality: finality.watermarks ? {
      observed: finality.watermarks.observed,
      safe: finality.watermarks.safe,
      finalized: finality.watermarks.finalized,
      read_at: finality.watermarks.read_at,
      note: finality.watermarks.safe ? "safe/finalized are the provider's served tags" : "provider serves no safe/finalized tag; nothing is claimed beyond unconfirmed",
    } : null,
    trust: { tiers: { ...trustStats }, pinned_fetch_rejected: sampler.pinnedFetchRejected ?? 0, head_tracker_idle_ticks: sampler.headTrackerIdle ?? 0, head_tracker_min_lag: HEAD_TRACKER_MIN_LAG, note: "provider-testimony = JSON from one hosted RPC; hash-pinned = fetched by exact blockHash with every log's blockHash matching; header-verified is reserved and not implemented" },
    verify: { ...verifyStats, proven_issuers: officialStocks.values().filter(entry => issuerIdentityFor(entry.address)).length, official_catalog: officialStocks.status(), issuer_registry: ISSUER_REGISTRY_PATH ? "file" : "memory", schema: VERIFY_SCHEMA, limits: { per_client_per_min: VERIFY_RATE_PER_MIN, live_probes_per_min: VERIFY_PROBES_PER_MIN, batch_max: VERIFY_BATCH_MAX } },
    platform: { configured: platform.contracts.size > 0, roles: [...platform.contracts.keys()], assets: platform.assets.length, probe: platform.probe, as_of_block: platform.asOfBlock, config_errors: platform.errors },
    oracle: { ...oracleStats, enabled: ORACLE_ENABLED, note: "Chainlink equity feeds: issuer identity via official chain/address directory; interface/pause checked separately, event-time round with heartbeat staleness; reference only, execution price stays primary" },
    datasets: {
      chain_head: headLive ? "live" : "unavailable",
      tape: indexer.liveTape.length
        ? "sampled observed swaps"
        : DEMO_MODE ? "snapshot" : "unavailable",
      analytics: DEMO_MODE ? "snapshot" : "observed-history",
      observed_views: DEMO_MODE ? "snapshot" : "observed-history",
    },
  };
}

// The tape response measured 502,869 bytes raw and 55,876 gzipped, so anything
// past a packet or two is worth compressing when the client accepts it.
const COMPRESS_MIN_BYTES = 1_400;

// Token symbols and names are attacker-controlled and are rendered by the page.
// Nothing reaches an HTML parser today -- rows are built with textContent and
// the one innerHTML sink escapes every interpolation -- but that is a property
// of the current code, not an enforced boundary. This header is the boundary.
//
// Derived from what the pages actually load: scripts, stylesheets and the
// self-hosted fonts (fonts/, OFL) all same-origin, a data: SVG favicon, and
// same-origin fetch plus the /ws WebSocket. No page contacts a font CDN. No inline <script> and no inline <style> exist, so neither
// needs 'unsafe-inline'; the one JS style write goes through CSSOM
// (element.style.animation), which CSP does not govern.
const CSP = [
  "default-src 'none'",
  "script-src 'self'",
  "style-src 'self'",
  "font-src 'self'",
  "img-src 'self' data:",
  // 'self' covers the same-origin ws:/wss: upgrade in current browsers, so no
  // scheme literals are needed and the policy stays portable behind a proxy.
  "connect-src 'self'",
  "base-uri 'none'",
  "form-action 'self'",
  "frame-ancestors 'none'",
  "object-src 'none'",
].join("; ");

// Privy React SDK directives per docs.privy.io/security/implementation-guide/content-security-policy (WalletConnect
// verify/relay hosts included because the modal offers external wallets). Applied only when Privy is configured.
const CSP_WITH_PRIVY = [
  "default-src 'none'",
  "script-src 'self' https://challenges.cloudflare.com",
  "style-src 'self' 'unsafe-inline' https://fonts.googleapis.com",
  "font-src 'self' https://fonts.gstatic.com",
  "img-src 'self' data: blob:",
  "connect-src 'self' https://auth.privy.io https://*.rpc.privy.systems https://explorer-api.walletconnect.com wss://relay.walletconnect.com wss://relay.walletconnect.org wss://www.walletlink.org",
  "frame-src https://auth.privy.io https://verify.walletconnect.com https://verify.walletconnect.org https://challenges.cloudflare.com",
  "child-src https://auth.privy.io https://verify.walletconnect.com https://verify.walletconnect.org",
  "worker-src 'self'",
  "base-uri 'none'",
  "form-action 'self'",
  "frame-ancestors 'none'",
  "object-src 'none'",
].join("; ");
const SECURITY_HEADERS = {
  "content-security-policy": CSP,
  "x-content-type-options": "nosniff",
  "referrer-policy": "no-referrer",
  "permissions-policy": "camera=(), microphone=(), geolocation=(), payment=(), usb=()",
  ...(/^https:\/\//.test(process.env.PUBLIC_ORIGIN || "") ? { "strict-transport-security": "max-age=31536000" } : {}),
};
// Privy's wider policy (inline styles, its hosts) applies to the account page and its bundle only.
const PRIVY_PATHS = /^\/(account\/?|account\.html|account-privy\.js|api\/account\/.*)$/;
function securityHeadersFor(request) {
  const privy = typeof PRIVY_ENABLED !== "undefined" && PRIVY_ENABLED && PRIVY_PATHS.test(String(request?.url || "").split("?")[0]);
  return privy ? { ...SECURITY_HEADERS, "content-security-policy": CSP_WITH_PRIVY } : SECURITY_HEADERS;
}
const gzipAsync = promisify(gzipCallback);

function acceptsGzip(request) {
  return /\bgzip\b/i.test(request?.headers?.["accept-encoding"] || "");
}

// body: { raw, gzip } -- gzip is null when the payload is too small to be worth it.
function writePacked(request, response, body, headers, status = 200) {
  if (response.headersSent || response.destroyed) return;
  const base = { ...securityHeadersFor(request), ...headers, vary: "accept-encoding" };
  if (body.gzip && acceptsGzip(request)) {
    response.writeHead(status, { ...base, "content-encoding": "gzip", "content-length": body.gzip.length });
    response.end(body.gzip);
    return;
  }
  response.writeHead(status, { ...base, "content-length": body.raw.length });
  response.end(body.raw);
}

// Compression runs on the libuv pool: a synchronous gzip per request let a
// request loop against large payloads stall ingestion on the event loop.
function sendBody(request, response, buffer, headers, status = 200) {
  if (!acceptsGzip(request) || buffer.length < COMPRESS_MIN_BYTES) { writePacked(request, response, { raw: buffer, gzip: null }, headers, status); return; }
  gzipAsync(buffer).then(
    packed => writePacked(request, response, { raw: buffer, gzip: packed }, headers, status),
    () => writePacked(request, response, { raw: buffer, gzip: null }, headers, status),
  );
}

// Computed JSON views are shared across clients for API_CACHE_MS: N pollers
// cost one computation and one compression per window, not N.
const API_CACHE_MS = Math.max(0, Number(process.env.API_CACHE_MS ?? 2_000));
const apiCache = createResponseCache({ ttlMs: API_CACHE_MS });
async function cachedJson(request, response, key, compute) {
  if (!API_CACHE_MS) { jsonResponse(response, await compute(), 200, request); return; }
  writePacked(request, response, await apiCache.get(key, compute), { "cache-control": "no-store", "content-type": "application/json; charset=utf-8" }, 200);
}
// Every /api/* request draws from a per-client bucket (the account and verify
// routes keep their own, tighter limits on top).
const API_RATE_PER_SEC = Math.max(1, Number(process.env.API_RATE_PER_SEC || 10));
const apiLimiter = createLimiter({ capacity: Math.max(1, Number(process.env.API_BURST || 300)), refillPerSecond: API_RATE_PER_SEC });
const staticCache = createStaticCache({ root: ROOT });
const httpErrors = { handled: 0, unhandled_rejections: 0, last: null };

function jsonResponse(response, value, status = 200, request = null) {
  sendBody(request, response, Buffer.from(JSON.stringify(value)), {
    "cache-control": "no-store",
    "content-type": "application/json; charset=utf-8",
  }, status);
}

function websocketFrame(value) {
  const payload = Buffer.from(JSON.stringify(value));
  if (payload.length < 126) return Buffer.concat([Buffer.from([0x81, payload.length]), payload]);
  if (payload.length < 65_536) {
    const header = Buffer.alloc(4);
    header[0] = 0x81;
    header[1] = 126;
    header.writeUInt16BE(payload.length, 2);
    return Buffer.concat([header, payload]);
  }
  const header = Buffer.alloc(10);
  header[0] = 0x81;
  header[1] = 127;
  header.writeBigUInt64BE(BigInt(payload.length), 2);
  return Buffer.concat([header, payload]);
}

function controlFrame(opcode, payload = Buffer.alloc(0)) {
  return Buffer.concat([Buffer.from([0x80 | opcode, payload.length]), payload.subarray(0, 125)]);
}

// Minimal inbound frame reader: browsers mask their frames and expect a pong
// for every ping and a close frame in reply to their close.
function readClientFrames(socket, chunk) {
  socket.inbound = socket.inbound ? Buffer.concat([socket.inbound, chunk]) : chunk;
  while (socket.inbound.length >= 2) {
    const buffer = socket.inbound;
    const opcode = buffer[0] & 0x0f;
    const masked = (buffer[1] & 0x80) !== 0;
    let length = buffer[1] & 0x7f;
    let offset = 2;
    if (length === 126) {
      if (buffer.length < offset + 2) return;
      length = buffer.readUInt16BE(offset);
      offset += 2;
    } else if (length === 127) {
      if (buffer.length < offset + 8) return;
      const big = buffer.readBigUInt64BE(offset);
      if (big > 1_000_000n) { socket.destroy(); return; }
      length = Number(big);
      offset += 8;
    }
    const maskKey = masked ? buffer.subarray(offset, offset + 4) : null;
    if (masked) offset += 4;
    if (buffer.length < offset + length) return;

    const payload = Buffer.from(buffer.subarray(offset, offset + length));
    if (maskKey) for (let i = 0; i < payload.length; i += 1) payload[i] ^= maskKey[i % 4];
    socket.inbound = buffer.subarray(offset + length);

    if (opcode === 0x8) {
      sendBounded(socket,controlFrame(0x8, payload.subarray(0, 2)));
      sockets.delete(socket);
      socket.end();
      return;
    }
    if (opcode === 0x9) sendBounded(socket,controlFrame(0xa, payload));
  }
}

let lastStatusBroadcast = 0;
let statusBroadcastTimer;

// Coalesce status envelopes to at most one per second; fills are never delayed.
function broadcastStatus() {
  if(!sockets.size)return;
  const now = Date.now();
  const since = now - lastStatusBroadcast;
  if (since >= 1_000) {
    lastStatusBroadcast = now;
    broadcast({ type: "status", data: statusPayload() });
    return;
  }
  if (statusBroadcastTimer) return;
  statusBroadcastTimer = setTimeout(() => {
    statusBroadcastTimer = null;
    lastStatusBroadcast = Date.now();
    broadcast({ type: "status", data: statusPayload() });
  }, 1_000 - since);
}

function broadcast(value) {
  if(!sockets.size)return;
  const frame = websocketFrame(value);
  for (const socket of sockets) {
    if (!sendBounded(socket,frame)) sockets.delete(socket);
  }
}

// state.json is only read when there is no durable capture, so it is only
// written then: at most once per STATE_PERSIST_MS, via tmp + rename so a crash
// mid-write never leaves a truncated checkpoint. (It was rewritten up to 4x/s
// with the capture enabled, ~1.7 MB each, and never read.)
const STATE_PERSIST_MS = Math.max(1_000, Number(process.env.STATE_PERSIST_MS || 60_000));
function schedulePersist() {
  if (RPC_DISABLED || persistTimer || capturePaused() || captureStore) return;
  persistTimer = setTimeout(async () => {
    persistTimer = null;
    if (capturePaused()) return;
    const temporary = `${STATE_PATH}.${process.pid}.tmp`;
    try {
      await mkdir(dirname(STATE_PATH), { recursive: true });
      await writeFile(temporary, JSON.stringify({
        chainId: indexer.chainId,
        lastBlock: indexer.lastBlock,
        lastHash: indexer.lastHash,
        liveTape: indexer.liveTape,
        largeTape: indexer.largeTape.slice(0, MAX_LARGE_TAPE),
      }), "utf8");
      await rename(temporary, STATE_PATH);
    } catch (error) {
      console.warn(`checkpoint write failed: ${error.message}`);
      await unlink(temporary).catch(() => {});
    }
  }, STATE_PERSIST_MS);
  persistTimer.unref?.();
}

async function restoreState() {
  if (captureStore) {
    const savedTarget = captureStore.getMetadata("history_target");
    try { if (savedTarget) history.to = JSON.parse(savedTarget).block_number; } catch { /* invalid checkpoint is not evidence */ }
    const start = captureStore.getMetadata("history_start");
    if (history.from === null && start !== null) history.from = Number(start);
    const evidence = await captureStore.canonicalEvidenceChunked();
    for (const [token, metadata] of evidence.tokenMetadata) rememberMetadata(token, metadata);
    poolRegistry = new PoolRegistry({ records: [...evidence.poolProofs.values()] });
    const cursor = captureStore.cursor();
    bootCursorBlock = cursor?.number ?? null;
    if (!cursor) captureStore.setMetadata("decoder_version", DECODER_VERSION);
    if (cursor) {
      indexer.lastBlock = cursor.number;
      indexer.lastHash = cursor.hash;
      for (const proof of poolRegistry.snapshot()) if (proof?.address) observedPoolIdentities.add(proof.address);
      indexer.liveTape = captureStore.recentFills(MAX_TAPE);
      indexer.largeTape = captureStore.recentLargeFills(LARGE_TRADE_USD, MAX_LARGE_TAPE);
      for (const block of captureStore.recentBlocks(MAX_PROCESSED_BLOCKS)) {
        processedBlocks.set(block.number, block.hash);
      }
      // Deferred: the tape and large buffer above are enough to serve
      // immediately, so the heavier derived rebuild yields to the event loop
      // rather than holding boot hostage.
      // A decoder upgrade rebuilds the fill projection from the raw events
      // BEFORE ingest connects, so replayed prices never interleave with live
      // ones. Batches yield to the event loop and the tape above serves from
      // the database meanwhile; the stream gap this opens is backfilled or
      // recorded like any other. A failure leaves the version unset, so the
      // next boot retries; per-block replacement makes that safe.
      try {
        const repriced = await repriceCapture({
          store: captureStore, decoderVersion: DECODER_VERSION,
          tradesFromLogs: (number, stamp, transfers, swaps, senders) => tradesFromLogs(number, stamp, transfers, swaps, senders, { verifiedOnly: true, full: true }),
          prepareBlock: ({ block, evidence }) => {
            activePoolProofs = new Map((evidence.poolProofs || []).filter(([key, pool]) =>
              key === pool?.address && pool.proof?.chainId === EXPECTED_CHAIN_ID && pool.proof.blockNumber === block.number && pool.proof.blockHash === block.hash
              && SUPPORTED_POOL_FACTORIES[EXPECTED_CHAIN_ID]?.some(factory => factory.address === pool.factory && factory.protocol === pool.protocol)));
            tokenMetadata.clear();
            const hadConcentratedProof = (evidence.poolProofs || []).filter(([, pool]) => pool?.protocol !== "v4").length;
            return { tokenMetadata: evidence.tokenMetadata, projectionComplete: hadConcentratedProof === activePoolProofs.size && evidence.projection_complete };
          },
          rememberMetadata,
          tokenMetadata, priceBook, swapTopics: SWAP_TOPICS, sampler,
          batchBlocks: 50, yieldBetweenBatches: () => new Promise((resolve) => setImmediate(resolve)),
        });
        if (!repriced.skipped) {
          console.log(`capture repriced ${repriced.previous_version ?? "unversioned"} -> ${DECODER_VERSION}: ${repriced.blocks} blocks, fills ${repriced.fills_before} -> ${repriced.fills_after}, dangling removed ${repriced.dangling_removed}`);
          indexer.liveTape = captureStore.recentFills(MAX_TAPE);
          indexer.largeTape = captureStore.recentLargeFills(LARGE_TRADE_USD, MAX_LARGE_TAPE);
        }
      } catch (error) {
        indexer.lastError = `capture reprice failed: ${error.message}`;
        console.warn(indexer.lastError);
      }
      await new Promise(resolve => setImmediate(resolve));
      {
        try {
          for (const fill of captureStore.recentFills(MAX_ACCOUNTING_FILLS)) rememberAccounting(fill);
          const restored = captureStore.recentFills(MAX_ANALYTICS_REPLAY_FILLS);
          for (const fill of restored) observedAnalyticsRows.set(fill.id, fill);
          rebuildDerivedState(restored.filter(fill => fill.pool_verified));
          for (const [token, price] of priceBook) confirmedPrices.set(token, price);
          rebuildDerivedState(restored);
        } catch (error) {
          indexer.lastError = `startup replay failed: ${error.message}`;
        }
      }
      return;
    }
  }
  try {
    const raw = await readFile(STATE_PATH, "utf8");
    if (!raw.trim()) return;
    const saved = JSON.parse(raw);
    if (saved.chainId !== EXPECTED_CHAIN_ID) return;
    indexer.lastBlock = saved.lastBlock ?? null;
    indexer.lastHash = saved.lastHash ?? null;
    indexer.liveTape = Array.isArray(saved.liveTape) ? saved.liveTape.filter(fill => fill.pool_verified).slice(0, MAX_TAPE) : [];
    indexer.largeTape = Array.isArray(saved.largeTape)
      ? saved.largeTape.filter((fill) => Number.isFinite(Number(fill.ts))).slice(0, MAX_LARGE_TAPE)
      : [];
    for (const fill of indexer.liveTape) rememberAccounting(fill);
    rebuildDerivedState(indexer.liveTape.filter(fill => fill.pool_verified));
  } catch (error) {
    if (error.code !== "ENOENT") console.warn(`checkpoint read failed: ${error.message}`);
  }
}

// Swap legs are paired in swap-legs.mjs: per Uniswap V4 Swap log when the
// transaction carries any (every V4 pool shares one PoolManager address, so
// transfer topology cross-pairs legs of different pools), by transfer
// topology otherwise.

// The push path carries no block body, so there is no tx.from. The address at
// the centre of a transaction's token flow -- highest degree in the transfer
// graph, excluding the pools -- is the router or wallet driving it. This is a
// derived actor, not an authenticated sender, and rows say so via `wallet_source`.
function principalActor(logs, pools) {
  const degree = new Map();
  for (const log of logs) {
    for (const topic of [log.topics[1], log.topics[2]]) {
      const address = topicAddress(topic);
      if (!address || address === ZERO_ADDRESS || pools.has(address)) continue;
      degree.set(address, (degree.get(address) ?? 0) + 1);
    }
  }
  let best = null;
  for (const [address, count] of degree) {
    if (!best || count > degree.get(best)) best = address;
  }
  return best;
}

function isAnchor(token) {
  const metadata = tokenMetadata.get(token);
  return Boolean(trustedAnchor(TRUSTED_ANCHORS, token, metadata)?.metadata_matches);
}

// Prices carry a hop count: 0 is a stablecoin, 1 is a token quoted straight
// against one, 2+ is a token quoted through another inferred price. Depth, not
// just direct/derived, is what tells a solid quote from a shaky one.
function priceOf(token, blockNumber) {
  if (isAnchor(token)) return { usd: 1, hops: 0 };
  const entry = priceBook.get(token);
  if (!entry) return null;
  if (entry.block > blockNumber || blockNumber - entry.block > PRICE_TTL_BLOCKS) return null;
  return entry;
}

function recordPrice(token, usd, blockNumber, hops, timestamp = headTimestamps.get(blockNumber) ?? null) {
  if (!Number.isFinite(usd) || usd <= 0 || isAnchor(token) || hops > MAX_PRICE_HOPS) return;
  // A deeper inference must never displace a shallower one that is still fresh:
  // a one-hop derivation through a thin pool can be badly off.
  const existing = priceBook.get(token);
  if (existing && existing.block <= blockNumber && existing.hops < hops && blockNumber - existing.block <= PRICE_TTL_BLOCKS) return;
  priceBook.set(token, { usd, block: blockNumber, hops, timestamp });
  if (priceBook.size > MAX_PRICE_BOOK) {
    let stalest = null;
    for (const [address, price] of priceBook) {
      if (!stalest || price.block < priceBook.get(stalest).block) stalest = address;
    }
    if (stalest) priceBook.delete(stalest);
  }
}

// Anchored pass first: any leg holding a stablecoin prices the other side at one
// hop. Then repeated passes carry prices across legs, each one hop deeper, so a
// token reached only through a chain is marked as such.
function updatePriceBook(legs, blockNumber) {
  for (const leg of legs) {
    const gaveAnchor = isAnchor(leg.gave.token);
    const gotAnchor = isAnchor(leg.got.token);
    if (gaveAnchor === gotAnchor) continue;
    if (gaveAnchor) recordPrice(leg.got.token, leg.gave.amount / leg.got.amount, blockNumber, 1);
    else recordPrice(leg.gave.token, leg.got.amount / leg.gave.amount, blockNumber, 1);
  }
  for (let pass = 0; pass < MAX_PRICE_HOPS; pass += 1) {
    let changed = false;
    for (const leg of legs) {
      const gavePrice = priceOf(leg.gave.token, blockNumber);
      const gotPrice = priceOf(leg.got.token, blockNumber);
      if (!gavePrice && !gotPrice) continue;
      if (gavePrice && (!gotPrice || gotPrice.hops > gavePrice.hops + 1)) {
        const before = priceBook.get(leg.got.token)?.hops;
        recordPrice(leg.got.token, gavePrice.usd * leg.gave.amount / leg.got.amount, blockNumber, gavePrice.hops + 1);
        if (priceBook.get(leg.got.token)?.hops !== before) changed = true;
      } else if (gotPrice && (!gavePrice || gavePrice.hops > gotPrice.hops + 1)) {
        const before = priceBook.get(leg.gave.token)?.hops;
        recordPrice(leg.gave.token, gotPrice.usd * leg.got.amount / leg.gave.amount, blockNumber, gotPrice.hops + 1);
        if (priceBook.get(leg.gave.token)?.hops !== before) changed = true;
      }
    }
    if (!changed) break;
  }
}

// key -> address -> observed evidence for that contract
const symbolRegistry = new Map();

function registerSymbol(token, symbol, usd, blockNumber) {
  const key = symbolKey(symbol);
  if (!key) return false;
  if (!symbolRegistry.has(key)) {
    symbolRegistry.set(key, new Map());
    evictOldest(symbolRegistry, MAX_SYMBOL_KEYS);
  }
  const contracts = symbolRegistry.get(key);
  const wasColliding = contracts.size > 1;
  if (!contracts.has(token)) {
    if (contracts.size >= MAX_SYMBOL_CONTRACTS_PER_KEY) {
      sampler.symbolContractsDropped += 1;
      return false;
    }
    contracts.set(token, { symbol, trades: 0, volumeUsd: 0, firstBlock: blockNumber });
  }
  const entry = contracts.get(token);
  entry.trades += 1;
  entry.volumeUsd += Number(usd) || 0;
  entry.symbol = symbol;
  // True only on the transition, so the existing tape is re-marked once.
  return !wasColliding && contracts.size > 1;
}

// Dominance is by observed traded value, which is evidence rather than a verdict:
// the tape flags every contract sharing a key, including the busiest one, because
// a holder of the real token still needs to check the address.
// includeSelf: the verify endpoint asks about contracts that may never have
// traded here; the queried contract still counts as a claimant of the ticker.
function collisionFor(token, symbol, { includeSelf = false } = {}) {
  const key = symbolKey(symbol);
  const known = key && symbolRegistry.get(key);
  const contracts = includeSelf && known && !known.has(token)
    ? new Map([...known, [token, { symbol, trades: 0, volumeUsd: 0, firstBlock: null }]])
    : known;
  if (!contracts || contracts.size < 2) return null;
  let dominant = null;
  for (const [address, entry] of contracts) {
    if (!dominant || entry.volumeUsd > contracts.get(dominant).volumeUsd) dominant = address;
  }
  const issuers = [...contracts.keys()].filter((address) => Boolean(issuerIdentityFor(address)));
  return {
    key,
    peers: contracts.size - 1,
    dominant: dominant === token,
    tag: shortTags([...contracts.keys()]).get(token),
    // A ticker that an issuer-named token shares with plain contracts is the
    // case worth looking at hardest.
    issuerInGroup: issuers.length > 0,
  };
}

const officialStocks = createOfficialStockRegistry({
  path: process.env.OFFICIAL_STOCK_CACHE_PATH === "" ? null : resolve(ROOT, process.env.OFFICIAL_STOCK_CACHE_PATH || "runtime/official-stocks.json"),
  seedPath: process.env.OFFICIAL_STOCK_SEED_PATH === "" ? null : resolve(ROOT, process.env.OFFICIAL_STOCK_SEED_PATH || "data/official-stocks.json"),
  chainId: EXPECTED_CHAIN_ID, signal: shutdownController.signal,
});
const issuerIdentityFor = token => officialStocks.get(token);
const stockQuotes = createStockQuoteClient({issuers:()=>officialStocks.values(),signal:shutdownController.signal});
const stockActivity = createStockActivityClient({rpcBatch:calls=>rpcBatch(calls,RPC_HTTP_URL,{allowPartial:true}),signal:shutdownController.signal});
// Rolling dashboard state: retained stock tape rows and Robinhood quote history. Memory only; resets on restart.
const stockPulse=createStockPulse({maxRows:Math.max(100,Number(process.env.STOCK_PULSE_MAX_ROWS||5000)),maxAgeSeconds:Math.max(600,Number(process.env.STOCK_PULSE_MAX_AGE_SECONDS||24*3600))});
const STOCK_PULSE_COLLECT_MS=Math.max(5000,Number(process.env.STOCK_PULSE_COLLECT_MS||20000));
// Money flow through official stock tokens: every decoded stock swap leg and every mint/burn, 24 h in memory.
const stockFlow=createStockFlow({maxAgeSeconds:Math.max(600,Number(process.env.STOCK_FLOW_MAX_AGE_SECONDS||24*3600)),maxFills:Math.max(1000,Number(process.env.STOCK_FLOW_MAX_FILLS||50000))});
const stockSymbolFor=token=>issuerIdentityFor(token)?.symbol??null;
let stockQuoteTimer = null;
async function pollStockQuotes() {
  await stockQuotes.refresh();
  stockPulse.ingestQuotes(officialStocks.values().map(issuer=>{const q=stockQuotes.get(issuer.address);return {token:issuer.address,symbol:issuer.symbol,mid:q.underlying_mid_usd,generated_at:q.generated_at};}));
  if (!stopping) { stockQuoteTimer = setTimeout(pollStockQuotes, 15000); stockQuoteTimer.unref?.(); }
}
async function refreshOfficialStocks() {
  const result = await officialStocks.refresh();
  if (result.updated) {
    for (const issuer of officialStocks.values()) seedIssuer(issuer);
    // A successful poll of an unchanged catalog is not an evidence revision:
    // only changed content invalidates verdicts and rebuilds derived state.
    if (result.changed) {
      verifyCache.clear();
      rebuildDerivedState([...observedAnalyticsRows.values()]);
    }
  }
  return result.updated;
}
const issuerRegistry = createIssuerRegistry({ path: ISSUER_REGISTRY_PATH, onError: (error) => console.warn(`issuer registry: ${error.message}`) });

// Seed known symbols with zero trades. collisionFor checks official membership
// separately; loading a legacy candidate must never authenticate it.
function seedIssuer(issuer) {
  const key = symbolKey(issuer.symbol);
  if (!key) return;
  if (!symbolRegistry.has(key)) symbolRegistry.set(key, new Map());
  const contracts = symbolRegistry.get(key);
  if (!contracts.has(issuer.address)) contracts.set(issuer.address, { symbol: issuer.symbol, trades: 0, volumeUsd: 0, firstBlock: issuer.block });
  if (!tokenMetadata.get(issuer.address)?.resolved) {
    rememberMetadata(issuer.address, { decimals: issuer.decimals, name: issuer.name, symbol: issuer.symbol, issuer: true, resolved: true });
  }
}
for (const issuer of issuerRegistry.load()) seedIssuer(issuer);
for (const issuer of officialStocks.values()) seedIssuer(issuer);

function rememberVerifiedIssuer(token, metadata, probe, block = null) {
  if (!probe?.equity || !metadata?.resolved || !metadata.symbol) return false;
  const remembered = issuerRegistry.remember({ address: token, symbol: metadata.symbol, name: metadata.name, decimals: metadata.decimals, block });
  if (remembered) seedIssuer(issuerRegistry.get(token));
  return remembered;
}

function collectStockCatalogCandidates(rows) {
  if (!Array.isArray(rows)) return;
  for (const row of rows) {
    const token = String(row?.token || "").toLowerCase();
    // This is not identity evidence; it merely bounds which contracts get a
    // later local probe. It is intentionally never exposed as a stock row.
    if ((row?.is_stock === true || row?.is_stock === 1) && /^0x[0-9a-f]{40}$/.test(token) && !issuerRegistry.has(token)) {
      if (!stockCatalog.candidates.has(token)) stockCatalog.candidates.set(token, { token, retry_at: 0 });
    }
  }
  while (stockCatalog.candidates.size > 5_000) stockCatalog.candidates.delete(stockCatalog.candidates.keys().next().value);
}

async function refreshStockCatalog() {
  if (RPC_DISABLED || stopping || stockCatalog.running) return;
  stockCatalog.running = true;
  stockCatalog.last_attempt_at = Math.floor(Date.now() / 1000);
  try {
    const epoch = reorgEpoch;
    // Captured addresses are candidates only; their prices and classifications
    // never become current evidence. Discovery must work during provider outages.
    collectStockCatalogCandidates(fixtures.tape);
    collectStockCatalogCandidates([...tokenMetadata].filter(([, meta]) => meta?.resolved &&
      (meta.issuer || feedRegistry.byBase.has(String(meta.symbol).toUpperCase())))
      .map(([token]) => ({ token, is_stock: true })));
    collectStockCatalogCandidates(referenceTape.snapshot().tape);
    const now = Math.floor(Date.now() / 1000);
    const candidates = [...stockCatalog.candidates.values()]
      .filter(entry => !issuerRegistry.has(entry.token) && entry.retry_at <= now)
      .slice(0, STOCK_CATALOG_PROBES_PER_RUN).map(entry => entry.token);
    if (!candidates.length) return;
    const bundle = await readBlockSnapshot(rpc, async (_pinned, header) => {
      const metadata = await resolveTokenMetadataBatch(candidates, header);
      // One batch avoids sixteen sequential RPC slots and an expired block.
      const results = await rpcBatch(candidates.flatMap(token => [
        { method: "eth_call", params: [{ to: token, data: "0xa60bf13d" }, header.number] },
        { method: "eth_call", params: [{ to: token, data: "0x7706ba52" }, header.number] },
      ]), RPC_HTTP_URL, { allowPartial: true });
      const word = value => typeof value === "string" && /^0x[0-9a-f]{64}$/i.test(value);
      return new Map(candidates.map((token, i) => {
        const [multiplier, paused] = results.slice(i * 2, i * 2 + 2);
        const valid = word(multiplier) && word(paused) && BigInt(multiplier) > 0n && BigInt(paused) <= 1n;
        return [token, { entry: metadata.get(token), probe: valid ? {
          equity: true, oracle_paused: BigInt(paused) === 1n,
          ui_multiplier_text: scaleUnits(BigInt(multiplier), 18).text,
          evidence: "contract answered uiMultiplier() and oraclePaused()",
        } : null }];
      }));
    }, SNAPSHOT_POLICY);
    if (stopping || epoch !== reorgEpoch) throw new Error("Discovery interrupted; retrying after chain update");
    stockCatalog.snapshot = bundle.snapshot;
    let added = false;
    for (const [token, result] of bundle.value) {
      if (result.entry?.resolved) rememberMetadata(token, result.entry);
      if (result.probe) { equityCache.set(token, result.probe); evictOldest(equityCache, 10_000); }
      if (rememberVerifiedIssuer(token, result.entry, result.probe, bundle.snapshot.block_number)) {
        added = true;
        stockCatalog.verified += 1;
      }
      stockCatalog.candidates.delete(token);
      if (!issuerRegistry.has(token)) stockCatalog.candidates.set(token, { token, retry_at: now + 300 });
    }
    if (added) rebuildDerivedState([...observedAnalyticsRows.values()]);
    stockCatalog.last_success_at = Math.floor(Date.now() / 1000);
    stockCatalog.last_error = null;
  } catch (error) {
    stockCatalog.last_error = error.message;
  } finally {
    stockCatalog.running = false;
  }
}

function requestStockCatalogRefresh() {
  const now = Math.floor(Date.now() / 1000);
  if (RPC_DISABLED || stockCatalog.running || (stockCatalog.last_attempt_at !== null && now - stockCatalog.last_attempt_at < 60)) return;
  // Public enrichment runs independently; it cannot hold up local discovery.
  const timer = setTimeout(() => {
    void referenceTape.read().catch(() => {});
    void refreshStockCatalog();
  }, 0);
  timer.unref?.();
}

// Offline mode never resolves metadata on-chain, so the snapshot rows are the
// only source of a token's ticker. Remember them as unresolved (no contract
// call backs them) so verify can still key a ticker collision.
if (RPC_DISABLED) {
  for (const fill of fixtures.tape) {
    if (!fill?.token || !fill.symbol) continue;
    if (!tokenMetadata.has(fill.token)) {
      rememberMetadata(fill.token, { decimals: null, name: fill.name ?? null, symbol: fill.symbol, issuer: Boolean(fill.issuer), resolved: false, retryAfterBlock: 0 });
    }
    registerSymbol(fill.token, fill.symbol, fill.usd, fill.block);
  }
}

function annotateCollision(fill) {
  const collision = collisionFor(fill.token, fill.symbol);
  fill.symbol_key = collision?.key ?? symbolKey(fill.symbol);
  fill.symbol_collision = Boolean(collision);
  fill.symbol_peers = collision?.peers ?? 0;
  fill.symbol_dominant = collision ? collision.dominant : null;
  fill.symbol_tag = collision?.tag ?? null;
  fill.issuer = Boolean(issuerIdentityFor(fill.token));
  fill.is_stock = fill.issuer ? 1 : 0;
  fill.flags = (fill.flags || []).filter(flag => flag !== "ISSUER" && flag !== "DUPE SYMBOL");
  // Shares a ticker with an official issuer token but is not one itself.
  fill.shadows_issuer = Boolean(collision?.issuerInGroup && !fill.issuer);
  if (fill.issuer && !fill.flags.includes("ISSUER")) fill.flags.push("ISSUER");
  if (collision && !fill.flags.includes("DUPE SYMBOL")) fill.flags.push("DUPE SYMBOL");
  return fill;
}

function symbolCollisions() {
  const collisions = [];
  for (const [key, contracts] of symbolRegistry) {
    if (contracts.size < 2) continue;
    const tags = shortTags([...contracts.keys()]);
    const tokens = [...contracts].map(([address, entry]) => ({
      address,
      symbol: entry.symbol,
      name: tokenMetadata.get(address)?.name ?? null,
      issuer: Boolean(issuerIdentityFor(address)),
      tag: tags.get(address),
      trades: entry.trades,
      volume_usd: Number(entry.volumeUsd.toFixed(2)),
      first_block: entry.firstBlock,
    })).sort((left, right) => right.volume_usd - left.volume_usd);
    tokens.forEach((token, index) => { token.dominant = index === 0; });
    collisions.push({
      key,
      contracts: tokens.length,
      issuer_in_group: tokens.some((token) => token.issuer),
      tokens,
    });
  }
  return collisions.sort((left, right) => right.contracts - left.contracts);
}

function symbolFor(token) {
  const metadata = tokenMetadata.get(token);
  return metadata?.symbol || shortAddress(token);
}

// One row per leg, seen from the trader's side: the quote asset is whichever
// side we can value, and the other side is what was bought or sold.
function fillFromLeg(leg, blockNumber, stamp, sender, venue, actor = null) {
  const gavePrice = priceOf(leg.gave.token, blockNumber);
  const gotPrice = priceOf(leg.got.token, blockNumber);

  // Whichever side sits closer to a stablecoin is the quote; the other side is
  // what was bought or sold.
  const gaveIsQuote = gavePrice && (!gotPrice || gavePrice.hops <= gotPrice.hops);
  const side = gaveIsQuote ? "buy" : gotPrice ? "sell" : "buy";
  const asset = gaveIsQuote ? leg.got : gotPrice ? leg.gave : leg.got;
  const quote = gaveIsQuote ? leg.gave : gotPrice ? leg.got : leg.gave;
  const quotePrice = gaveIsQuote ? gavePrice : gotPrice ?? null;

  const usd = quotePrice ? quote.amount * quotePrice.usd : null;
  const price = usd === null ? null : usd / asset.amount;
  const wallet = sender || leg.trader || actor || null;
  const trader = wallet ? tradersByAddress.get(wallet) : null;
  // Provenance describes THIS row's USD by how far it sits from real dollars:
  // "anchor" means a stablecoin moved in this very leg, "direct" means the quote
  // token was itself priced straight against one, "derived" means the quote was
  // an inference too. Only the last is an estimate worth flagging.
  const provenance = !quotePrice ? null
    : quotePrice.hops === 0 ? "anchor"
    : quotePrice.hops === 1 ? "direct"
    : "derived";

  const flags = [];
  if (!provenance) flags.push("UNPRICED");
  else if (provenance === "derived") flags.push("EST. PRICE");
  if (!tokenMetadata.get(asset.token)?.resolved) flags.push("UNKNOWN TOKEN");
  // The pool side was the native currency: the wrapped-coin leg is the
  // counterparty's wrap of it, or a synthesis from the Swap delta.
  if (leg.native) flags.push("NATIVE");
  // One settlement transfer covered several swaps; this side is the swap's
  // own delta from the Swap log, exact but before any hook fee.
  if (leg.netted) flags.push("NETTED");

  return {
    id: `${leg.log.transactionHash}:${leg.log.logIndex}:${asset.token}:${side}`,
    ts: stamp.ts,
    ts_estimated: stamp.estimated,
    tx: leg.log.transactionHash,
    side,
    usd,
    amount: asset.amount,
    // Exact base units and exact scaled text; `amount` above is a labelled
    // Number approximation kept for existing float math and display.
    ...(() => { const d = tokenMetadata.get(asset.token)?.decimals; const q = tokenMetadata.get(quote.token)?.decimals;
      const a = Number.isInteger(d) && asset.log?.data ? scaleUnits(asset.log.data, d) : null;
      const b = Number.isInteger(q) && quote.log?.data ? scaleUnits(quote.log.data, q) : null;
      return { amount_raw: a?.raw ?? null, amount_text: a?.text ?? null, amount_exact: a?.exact ?? null,
               quote_amount_raw: b?.raw ?? null, quote_amount_text: b?.text ?? null }; })(),
    price_kind: !provenance ? null : provenance === "anchor" ? "trade_spot" : "trade_spot_derived",
    price,
    new_position: 0,
    is_stock: 0,
    block: blockNumber,
    priced: provenance,
    quote_hops: quotePrice?.hops ?? null,
    tracked: Boolean(trader),
    handle: trader ? trader.handle : (wallet ? shortAddress(wallet) : "unknown"),
    display_name: trader ? trader.display_name : wallet,
    followers: trader ? trader.followers : null,
    wallet,
    // How the wallet was identified: the transaction sender when a block body
    // was available, the pool's counterparty in this leg, or the transaction's
    // highest-degree non-pool address.
    wallet_source: sender ? "tx-sender" : leg.trader ? "leg-counterparty" : wallet ? "tx-principal" : null,
    counterparty: leg.pool,
    // V4 pools share one manager address; the pool id tells them apart.
    pool_id: leg.pool_id ?? null,
    token: asset.token,
    symbol: symbolFor(asset.token),
    name: tokenMetadata.get(asset.token)?.name ?? null,
    symbol_resolved: Boolean(tokenMetadata.get(asset.token)?.resolved),
    quote_symbol: symbolFor(quote.token),
    quote_token: quote.token,
    quote_amount: quote.amount,
    // The leg's own venue(s) when pairing was per Swap log; the transaction's
    // venue set otherwise.
    venue: leg.venues?.join("+") ?? venue,
    mark: null,
    liquidity: null,
    pair_url: null,
    flags,
    origin: "live-rpc",
    decoder_version: DECODER_VERSION,
  };
}

async function ensureMetadata(tokens, blockNumber) {
  const wanted = [];
  for (const token of tokens) {
    const cached = tokenMetadata.get(token);
    if (cached && (cached.resolved || blockNumber < cached.retryAfterBlock)) continue;
    if (wanted.length >= MAX_NEW_TOKENS_PER_BLOCK) { sampler.unresolvedTokens += 1; continue; }
    wanted.push(token);
    if (cached) sampler.metadataRetries += 1;
  }
  if (!wanted.length) return;
  sampler.metadataCalls += 1;
  sampler.metadataTokens += wanted.length;
  const resolved = await resolveTokenMetadataBatch(wanted);
  for (const token of wanted) {
    const metadata = resolved.get(token) ?? placeholderMetadata(token);
    if (metadata.resolved) {
      rememberMetadata(token, metadata);
    } else {
      rememberMetadata(token, { ...metadata, retryAfterBlock: blockNumber + (metadata.transient ? 50 : METADATA_RETRY_BLOCKS) });
      sampler.unresolvedTokens += 1;
    }
  }
}

// Builds trades from logs that are already in hand. The log source is either the
// push subscription (complete coverage, no HTTP) or the HTTP fallback sampler.
function tradesFromLogs(blockNumber, stamp, transferLogs, swapLogs, senderByTx = new Map(), { verifiedOnly = false, full = false } = {}) {
  const poolsByTx = new Map();
  for (const log of swapLogs || []) {
    if (log.removed || !supportedSwap(log)) continue;
    if (verifiedOnly && log.topics[0] !== V4_SWAP_TOPIC && !activePoolProofs.has(log.address.toLowerCase())) continue;
    if (verifiedOnly && EXPECTED_CHAIN_ID !== 4663) continue;
    if (!poolsByTx.has(log.transactionHash)) poolsByTx.set(log.transactionHash, { pools: new Set(), venues: new Set(), swaps: [] });
    const entry = poolsByTx.get(log.transactionHash);
    entry.pools.add(log.address.toLowerCase());
    entry.venues.add(SWAP_TOPICS[log.topics[0]]);
    entry.swaps.push(log);
  }

  const swapTransfers = new Map();
  for (const log of transferLogs || []) {
    if (log.removed || !Array.isArray(log.topics) || log.topics.length < 3) continue;
    if (!poolsByTx.has(log.transactionHash)) continue;
    if (!swapTransfers.has(log.transactionHash)) swapTransfers.set(log.transactionHash, []);
    swapTransfers.get(log.transactionHash).push(log);
  }

  // Metadata resolution is a separate, budgeted worker: a token we cannot scale
  // yet simply produces no leg this block and is picked up on a later one, so
  // ingest is never blocked on an HTTP round trip.
  if (!full) for (const logs of swapTransfers.values()) for (const log of logs) queueMetadata(log.address.toLowerCase());
  const decimalsFor = (token) => tokenMetadata.get(token)?.decimals ?? null;

  const fills = [];
  for (const [transactionHash, logs] of swapTransfers) {
    const { pools, venues, swaps } = poolsByTx.get(transactionHash);
    const legs = swapLegs(logs, swaps, pools, decimalsFor, { wrappedNative: WRAPPED_NATIVE, stats: sampler, nativePools });
    while (nativePools.size > 10_000) nativePools.delete(nativePools.values().next().value);
    if (!legs.length) continue;
    updatePriceBook(legs, blockNumber);
    const venue = [...venues].sort().join("+");
    const sender = senderByTx.get(transactionHash) ?? null;
    const actor = sender ? null : principalActor(logs, pools);

    // Cyclic arbitrage touches the same token on several hops; keep the largest
    // leg per token and side so one trade is one row.
    const best = new Map();
    for (const leg of legs) {
      const fill = fillFromLeg(leg, blockNumber, stamp, sender, venue, actor);
      fill.log_index = hexNumber(leg.log.logIndex);
      fill.pool_verified = verifiedOnly;
      fill.wallet_settlement_verified = verifiedOnly && walletSettlementVerified(fill, logs);
      const key = `${fill.token}:${fill.side}`;
      const previous = best.get(key);
      if (!previous || (fill.usd ?? 0) > (previous.usd ?? 0)) best.set(key, fill);
    }
    fills.push(...best.values());
  }

  fills.sort((left, right) => (right.usd ?? 0) - (left.usd ?? 0));
  sampler.tradesSeen += fills.length;
  if (full) return fills;
  const admitted = fills.filter((fill) => (fill.usd ?? 0) >= MIN_TAPE_USD);
  if (admitted.length > MAX_FILLS_PER_BLOCK) sampler.truncatedBlocks += 1;
  return admitted.slice(0, MAX_FILLS_PER_BLOCK);
}

// HTTP fallback: used only when the log subscription is unavailable. Costs one
// batched request per block, which is what caps coverage on that path.
async function fetchBlockLogs(blockNumber, blockHash = null, endpoint = RPC_HTTP_URL) {
  const call = (method, params) => rpc(method, params, endpoint);
  const { block, logs, trust } = await fetchConsistentBlock(call, blockNumber, { hash: blockHash, topics: [TRANSFER_TOPIC, ...Object.keys(SWAP_TOPICS)], byHash: Boolean(finality.capabilities?.logs_by_block_hash) });
  const senderByTx = new Map(block.transactions.filter(tx => typeof tx === "object" && tx.from).map(tx => [tx.hash, tx.from.toLowerCase()]));
  return { block, trust, senderByTx, transferLogs: logs.filter(log => log.topics?.[0] === TRANSFER_TOPIC), swapLogs: logs.filter(log => SWAP_TOPICS[log.topics?.[0]]), status: "ok" };
}

async function indexFetchedBlock(number, fetched, endpoint = RPC_HTTP_URL) {
  if (stopping) return;
  await reorgPending;
  const epoch = reorgEpoch;
  const { block: header, transferLogs, swapLogs, senderByTx, trust } = fetched;
  const preparation = await prepareVerifiedBlock({
    rpc: (method, params) => method === "eth_chainId" ? cachedChainId(endpoint) : rpc(method, params, endpoint), rpcBatch: calls => rpcBatch(calls, endpoint, { allowPartial: true }), chainId: EXPECTED_CHAIN_ID, header, transferLogs, swapLogs, registry: poolRegistry,
    resolveMetadata: async (tokens, at) => {
      const resolved = new Map();
      for (let i = 0; i < tokens.length; i += MAX_METADATA_BATCH) {
        for (const [token, metadata] of await resolveTokenMetadataBatch(tokens.slice(i, i + MAX_METADATA_BATCH), at, endpoint)) resolved.set(token, metadata);
      }
      return resolved;
    },
  });
  await reorgPending;
  if (stopping) return;
  if (epoch !== reorgEpoch) throw new Error("reorg interrupted block preparation; retry required");
  // Exact-block accounting reads use only that block's metadata and verified
  // price lineage. Provisional stream observations cannot seed its valuations.
  const observedMetadata = new Map(tokenMetadata), observedPrices = new Map(priceBook);
  tokenMetadata.clear(); priceBook.clear();
  for (const [token, metadata] of preparation.tokenMetadata) rememberMetadata(token, metadata);
  for (const [token, price] of confirmedPrices) priceBook.set(token, price);
  headTimestamps.set(number, hexNumber(header.timestamp));
  activePoolProofs = preparation.poolProofs;
  for (const [address] of activePoolProofs) observedPoolIdentities.add(address);
  try {
    indexBlock(number, { ts: hexNumber(header.timestamp), estimated: false }, transferLogs, preparation.swapLogs, senderByTx, header, trust, { full: true, preparation, rawSwaps: swapLogs });
    confirmedPrices.clear();
    for (const [token, price] of priceBook) confirmedPrices.set(token, price);
    processing.verified_block = number;
    processing.verification_error = null;
  } finally {
    activePoolProofs = new Map();
    tokenMetadata.clear(); priceBook.clear();
    for (const [token, metadata] of observedMetadata) rememberMetadata(token, metadata);
    for (const [token, metadata] of preparation.tokenMetadata) {
      if (!tokenMetadata.get(token)?.resolved || (metadata.observed_block ?? -1) >= (tokenMetadata.get(token)?.observed_block ?? -1)) rememberMetadata(token, metadata);
    }
    for (const [token, price] of observedPrices) priceBook.set(token, price);
  }
  scheduleDerivedRebuild();
}

// A confirmed block used to replay up to 5,000 observed fills on the event loop
// every time (~1/s). Leading edge immediately, then at most once per second.
let derivedRebuildAt = 0, derivedRebuildTimer = null;
function scheduleDerivedRebuild() {
  const run = () => { derivedRebuildTimer = null; derivedRebuildAt = Date.now(); rebuildDerivedState([...observedAnalyticsRows.values()]); };
  if (derivedRebuildTimer) return;
  const wait = derivedRebuildAt + 1_000 - Date.now();
  if (wait <= 0) run(); else { derivedRebuildTimer = setTimeout(run, wait); derivedRebuildTimer.unref?.(); }
}

// The stream and the head tracker cover overlapping blocks, so a block is
// indexed once regardless of which reaches it first. The tape is far too short
// to dedupe by fill id across a ~2 minute stream delay.
const processedBlocks = new Map();

function alreadyProcessed(blockNumber, blockHash) {
  if (processedBlocks.has(blockNumber)) {
    const previousHash = processedBlocks.get(blockNumber);
    if (!blockHash || !previousHash || previousHash === blockHash) return true;
    forgetProcessedFrom(blockNumber);
  }
  processedBlocks.set(blockNumber, blockHash || null);
  while (processedBlocks.size > MAX_PROCESSED_BLOCKS) {
    processedBlocks.delete(processedBlocks.keys().next().value);
  }
  return false;
}

function forgetProcessedFrom(blockNumber) {
  for (const known of processedBlocks.keys()) {
    if (known >= blockNumber) processedBlocks.delete(known);
  }
}

function indexBlock(blockNumber, stamp, transferLogs, swapLogs, senderByTx, header = null, trust = TRUST_TIERS.testimony, { full = false, preparation = null, rawSwaps = swapLogs } = {}) {
  const firstLog = transferLogs?.[0] || swapLogs?.[0];
  const blockHash = header?.hash || firstLog?.blockHash || null;
  if (full) {
    pendingFills = pendingFills.filter(fill => fill.block !== blockNumber);
    indexer.liveTape = indexer.liveTape.filter(fill => fill.block !== blockNumber);
    indexer.largeTape = indexer.largeTape.filter(fill => fill.block !== blockNumber);
    let removedAccounting = false;
    for (const [id, fill] of accountingRows) if (fill.block === blockNumber) {accountingRows.delete(id);removedAccounting=true;}
    for (const [id, fill] of observedAnalyticsRows) if (fill.block === blockNumber) observedAnalyticsRows.delete(id);
    processedBlocks.delete(blockNumber);
    if(removedAccounting)accountingRevision += 1;
  }
  if (alreadyProcessed(blockNumber, blockHash)) { sampler.alreadyProcessedSkips = (sampler.alreadyProcessedSkips ?? 0) + 1; return; }
  const lossesBefore = [sampler.v2Unmatched, sampler.v3Unmatched, sampler.v4Unmatched, sampler.v2Unscaled, sampler.v3Unscaled, sampler.v4Unscaled].reduce((sum,n) => sum+n,0);
  const admittedSwaps = full ? swapLogs : swapLogs.filter(log => EXPECTED_CHAIN_ID === 4663 && (log.topics?.[0] === V4_SWAP_TOPIC || observedPoolIdentities.has(log.address?.toLowerCase())));
  const fills = tradesFromLogs(blockNumber, stamp, transferLogs, admittedSwaps, senderByTx, { verifiedOnly: full, full });
  stockFlow.ingestTransfers(stamp.ts, transferLogs, token => issuerIdentityFor(token), { priceFor: token => stockQuotes.get(token)?.token_mid_usd ?? null, blockNumber });
  if (processing.last_block === null || blockNumber >= processing.last_block) {
    processing.last_block = blockNumber; processing.last_ts = stamp.ts; processing.last_error = null;
  }
  if (preparation && [sampler.v2Unmatched, sampler.v3Unmatched, sampler.v4Unmatched, sampler.v2Unscaled, sampler.v3Unscaled, sampler.v4Unscaled].reduce((sum,n) => sum+n,0) > lossesBefore) preparation.projectionComplete = false;
  const ids = new Set(indexer.liveTape.map((fill) => fill.id));
  const fresh = [];
  for (const fill of fills.reverse()) {
    if (ids.has(fill.id)) continue;
    fill.block_hash = blockHash;
    fill.block_hash_verified = trust === TRUST_TIERS.pinned;
    fill.trust = trust;
    fill.canonicality = canonicality(blockNumber, finality.watermarks);
    trustStats[trust] = (trustStats[trust] ?? 0) + 1;
    // Optional event-time enrichment cannot create an unbounded RPC backlog.
    if (ORACLE_ENABLED && full && oracleEnrichments < 1) {
      oracleEnrichments++;
      enrichWithOracle(fill).catch(() => {}).finally(() => { oracleEnrichments--; });
    }
    const newlyColliding = registerSymbol(fill.token, fill.symbol, fill.usd, blockNumber);
    annotateCollision(fill);
    // A collision is only knowable once the second contract shows up, so rows
    // already on the tape are re-marked when that happens.
    if (newlyColliding) for (const existing of indexer.liveTape) annotateCollision(existing);
    indexer.liveTape.unshift(fill);
    ids.add(fill.id);
    recordAnalytics(fill);
    if (issuerIdentityFor(fill.token)) stockFlow.ingestFills([fill], stockSymbolFor);
    observedAnalyticsRows.set(fill.id, fill);
    while (observedAnalyticsRows.size > MAX_ANALYTICS_REPLAY_FILLS) observedAnalyticsRows.delete(observedAnalyticsRows.keys().next().value);
    if (full) rememberAccounting(fill);
    sampler.tradesIndexed += 1;
    if (fill.priced) {
      sampler.tradesPriced += 1;
      sampler.pricedBy[fill.priced] = (sampler.pricedBy[fill.priced] ?? 0) + 1;
    }
    fresh.push(fill);
    if ((fill.usd ?? 0) >= LARGE_TRADE_USD) indexer.largeTape.push(fill);
  }
  if (indexer.largeTape.length > MAX_LARGE_TAPE) {
    indexer.largeTape.sort((left, right) => right.ts - left.ts || right.block - left.block);
    indexer.largeTape = indexer.largeTape.slice(0, MAX_LARGE_TAPE);
  }
  indexer.liveTape.sort((left, right) => right.ts - left.ts || right.block - left.block);
  indexer.liveTape = indexer.liveTape.slice(0, MAX_TAPE);
  if (full) sampler.blocksIndexed += 1;
  sampler.lastIndexedBlock = Math.max(sampler.lastIndexedBlock ?? -1, blockNumber);
  if (captureStore && blockHash && !capturePaused()) {
    const record = {
      number: blockNumber,
      hash: blockHash,
      parentHash: header?.parentHash ?? null,
      timestamp: stamp?.ts ?? null,
      source: indexer.ingest,
      logs: [...(transferLogs || []), ...(rawSwaps || [])],
      fills: fresh,
      coverage: full ? "full_logs" : "partial",
      projection_complete: full && preparation?.projectionComplete === true,
      tokenMetadata: [...(preparation?.tokenMetadata || new Map([...new Set(fresh.flatMap(fill => [fill.token, fill.quote_token]))].map(token => [token, tokenMetadata.get(token)]).filter(([, metadata]) => metadata?.resolved)))],
      poolProofs: [...(preparation?.poolProofs || new Map())],
      senderByTx: [...(senderByTx || new Map())],
    };
    // The writer reports every refused block (overflow, failure, restart) through onDrop.
    // Never write inline on the main thread: that is the event-loop stall the worker exists to prevent.
    if (captureWriter) captureWriter.enqueue(record);
    else recordGap({ from: blockNumber, to: blockNumber, reason: "capture writer unavailable" });
  }
  // At full coverage a per-fill frame would mean hundreds of messages a second,
  // so fills go out in batches on a timer.
  if (full) {
    broadcast({ type: "projection-updated", data: { block: blockNumber } });
  }
  if (fresh.length) queueFills(fresh);
  schedulePersist();
}

// --- live analytics ----------------------------------------------------------
// The three bottom tabs were frozen fixtures: fetched once at page load and
// never updated. They are rebuilt here from the trade stream itself, so they
// move with the tape.
//
// Scope is deliberately "since this indexer started", not 24h or all-time.
// Anything needing history we do not hold -- 24h change, traded volume, pool
// liquidity, pool creation time -- stays null rather than being approximated
// from an observation window and presented as the real figure.
const MAX_TRACKED_TOKENS = Math.max(50, Number(process.env.MAX_TRACKED_TOKENS || 3_000));
const MAX_WALLETS_PER_TOKEN = Math.max(20, Number(process.env.MAX_WALLETS_PER_TOKEN || 400));
// How many recent trade prices back the median mark, and the minimum needed
// before a median is trusted over the price book.
const MARK_SAMPLE = Math.max(3, Number(process.env.MARK_SAMPLE || 41));
const MIN_MARK_SAMPLE = Math.max(1, Number(process.env.MIN_MARK_SAMPLE || 3));
// Replay bound for rebuilding derived state. This is deliberately small: at
// boot, 100,000 fills read from a multi-hundred-MB capture file and replayed
// synchronously blocked the event loop for ~93s while the HTTP server was
// already listening, so every request timed out. A reorg rebuild uses the same
// bound and has the same constraint.
const MAX_ANALYTICS_REPLAY_FILLS = Math.max(500, Number(process.env.MAX_ANALYTICS_REPLAY_FILLS || 5_000));
// Per token, the pools it traded in (by pool id, a route counting as one).
const MAX_POOLS_PER_TOKEN = Math.max(4, Number(process.env.MAX_POOLS_PER_TOKEN || 32));
const analytics = createLiveAnalytics({
  maxTrackedTokens: MAX_TRACKED_TOKENS,
  maxWalletsPerToken: MAX_WALLETS_PER_TOKEN,
  maxPoolsPerToken: MAX_POOLS_PER_TOKEN,
  markSample: MARK_SAMPLE,
  markFor,
  intradayEligible: (token) => Boolean(issuerIdentityFor(token)),
});
const { record: recordAnalytics, tokensView, flowView, radarView } = analytics;

function indexedBlock() {
  return sampler.lastIndexedBlock ?? streamBlock ?? indexer.lastBlock ?? 0;
}

// The median of recent observed trades, not the newest one. A single leg against
// an impersonating token or a thin pool cannot move it, and it needs no extra
// requests. Falls back to the price book only when this token has not traded
// enough times to have a sample of its own.
// Logs carry no timestamp, and the stream runs ~1,500 blocks behind, so those
// blocks' heads were never observed this run. Falling back to "now" stamped
// two-minute-old trades as current, which is worse than not knowing: it made
// the whole tape look fresh. Interpolate instead, from the newest head we do
// have and the block time measured between heads.
// Measured across a span, never between consecutive blocks. Block timestamps are
// whole seconds and this chain makes ~10 blocks per second, so most adjacent
// pairs differ by 0 and the few that differ by 1 would teach "1 second per
// block" -- a 10x overestimate that aged stream rows by 24 minutes instead of 2.
const blockTime = { seconds: 0.1, anchor: null };

function observeBlockTime(blockNumber, timestamp) {
  if (!blockTime.anchor) { blockTime.anchor = { block: blockNumber, ts: timestamp }; return; }
  const blocks = blockNumber - blockTime.anchor.block;
  const seconds = timestamp - blockTime.anchor.ts;
  if (blocks < 50 || seconds <= 0) return;
  blockTime.seconds = seconds / blocks;
  // Re-anchor periodically so a changing block time is tracked rather than
  // averaged over the whole process lifetime.
  if (blocks > 5_000) blockTime.anchor = { block: blockNumber, ts: timestamp };
}

function timestampFor(blockNumber) {
  const known = headTimestamps.get(blockNumber);
  if (known !== undefined) return { ts: known, estimated: false };
  if (indexer.lastBlock === null || indexer.lastHeadAt === null) {
    return { ts: Math.floor(Date.now() / 1_000), estimated: true };
  }
  const headTs = headTimestamps.get(indexer.lastBlock) ?? Math.floor(indexer.lastHeadAt / 1_000);
  const behind = indexer.lastBlock - blockNumber;
  return { ts: Math.round(headTs - behind * blockTime.seconds), estimated: true };
}

function markFor(token) {
  const stat = analytics.tokens.get(token);
  const sample = stat?.prices;
  if (sample && sample.length >= MIN_MARK_SAMPLE) {
    const sorted = [...sample].sort((left, right) => left - right);
    return sorted[Math.floor(sorted.length / 2)];
  }
  return priceOf(token, indexedBlock())?.usd ?? null;
}

function analyticsReady() {
  return analytics.tokens.size > 0;
}

function rebuildDerivedState(rows) {
  analytics.tokens.clear();
  symbolRegistry.clear();
  for (const issuer of officialStocks.values()) seedIssuer(issuer);
  priceBook.clear();
  const chronological = [...(rows || [])]
    .filter((fill) => fill?.id && fill?.token)
    .sort((left, right) => (left.block ?? 0) - (right.block ?? 0) || (left.ts ?? 0) - (right.ts ?? 0));
  const timestamps = chronological.map((fill) => Number(fill.ts)).filter(Number.isFinite);
  analytics.since = timestamps.length ? Math.min(...timestamps) : Math.floor(Date.now() / 1_000);
  for (const fill of chronological) {
    if (!tokenMetadata.has(fill.token) && fill.symbol) {
      rememberMetadata(fill.token, {
        decimals: null,
        name: fill.name ?? null,
        symbol: fill.symbol,
        issuer: Boolean(fill.issuer),
        resolved: false,
        retryAfterBlock: 0,
      });
    }
    registerSymbol(fill.token, fill.symbol, fill.usd, fill.block ?? 0);
    annotateCollision(fill);
    recordAnalytics(fill);
    const assetHops = Number.isFinite(Number(fill.quote_hops)) ? Number(fill.quote_hops) + 1 : MAX_PRICE_HOPS;
    if (Number.isFinite(fill.price)) recordPrice(fill.token, Number(fill.price), fill.block ?? 0, assetHops, fill.ts);
    if (fill.quote_token && Number.isFinite(fill.usd) && Number(fill.quote_amount) > 0) {
      recordPrice(fill.quote_token, Number(fill.usd) / Number(fill.quote_amount), fill.block ?? 0, fill.quote_hops ?? 1, fill.ts);
    }
  }
}

// --- metadata worker -------------------------------------------------------
// Decoupled from ingest: unknown tokens are queued and resolved at whatever
// rate the shared HTTP budget allows. A token without decimals simply yields no
// leg until it resolves, so the stream is never blocked on a round trip.
function queueMetadata(token) {
  const cached = tokenMetadata.get(token);
  if (cached && (cached.resolved || indexedBlock() < cached.retryAfterBlock)) return;
  if (metadataQueue.has(token)) return;
  // Dropping a token here only delays its symbol; it is re-queued the next time
  // the token trades, which is preferable to unbounded growth.
  if (metadataQueue.size >= MAX_METADATA_QUEUE) return;
  metadataQueue.add(token);
  // Measured: starting the worker per token produced 73 one-token batches in a
  // minute, each costing a full slot. A short debounce lets a burst coalesce.
  if (!metadataDebounce) metadataDebounce = setTimeout(() => { metadataDebounce = null; runMetadataWorker(); }, METADATA_DEBOUNCE_MS);
}

async function runMetadataWorker() {
  if (metadataRunning || RPC_DISABLED) return;
  metadataRunning = true;
  try {
    while (metadataQueue.size && !stopping) {
      const wanted = [];
      for (const token of metadataQueue) {
        metadataQueue.delete(token);
        const cached = tokenMetadata.get(token);
        if (cached?.resolved) continue;
        if (cached) sampler.metadataRetries += 1;
        wanted.push(token);
        if (wanted.length >= MAX_METADATA_BATCH) break;
      }
      if (!wanted.length) continue;
      sampler.metadataCalls += 1;
      sampler.metadataTokens += wanted.length;
      const blockNumber = indexer.lastBlock ?? 0;
      let resolved;
      try {
        const epoch = reorgEpoch;
        const bundle = await readBlockSnapshot(rpc, (_pinned, header) => resolveTokenMetadataBatch(wanted, header), SNAPSHOT_POLICY);
        if (stopping || epoch !== reorgEpoch) continue;
        resolved = bundle.value;
        processing.metadata_error = null;
      } catch (error) {
        if (isRateLimit(error)) { sampler.rateLimited += 1; widenBudget(); }
        processing.metadata_error = `token metadata: ${error.message}`;
        for (const token of wanted) rememberMetadata(token, { ...placeholderMetadata(token), retryAfterBlock: blockNumber + Math.min(METADATA_RETRY_BLOCKS, 300) });
        await sleep(Math.max(1000, limiter.intervalMs));
        continue;
      }
      for (const token of wanted) {
        const metadata = resolved.get(token) ?? placeholderMetadata(token);
        if (metadata.resolved) {
          rememberMetadata(token, metadata);
        } else {
          rememberMetadata(token, { ...metadata, retryAfterBlock: blockNumber + (metadata.transient ? 50 : METADATA_RETRY_BLOCKS) });
          sampler.unresolvedTokens += 1;
        }
      }
    }
  } finally {
    metadataRunning = false;
    sampler.pendingMetadata = metadataQueue.size;
  }
}

// --- batched fill delivery -------------------------------------------------
const FILLS_PER_FRAME = Math.max(1, Number(process.env.FILLS_PER_FRAME || 200));
function queueFills(fills) {
  const available = Math.max(0, MAX_PENDING_FILLS - pendingFills.length);
  if (fills.length > available) sampler.fillsDropped += fills.length - available;
  fills = fills.slice(0, available);
  pendingFills.push(...fills);
  if (fillFlushTimer) return;
  fillFlushTimer = setTimeout(() => {
    fillFlushTimer = null;
    if (!pendingFills.length) return;
    const batch = pendingFills;
    pendingFills = [];
    // Frames stay far below the 1 MB per-socket budget: one catch-up burst of
    // thousands of fills in a single frame disconnected every client at once.
    for (let index = 0; index < batch.length; index += FILLS_PER_FRAME) broadcast({ type: "fills", data: batch.slice(index, index + FILLS_PER_FRAME) });
  }, FILL_BATCH_MS);
}

// --- log stream ------------------------------------------------------------
const MAX_BUFFERED_BLOCKS = Math.max(4, Number(process.env.MAX_BUFFERED_BLOCKS || 64));
const MAX_METADATA_QUEUE = Math.max(64, Number(process.env.MAX_METADATA_QUEUE || 5_000));

function bufferFor(blockNumber) {
  if (!logBuffer.has(blockNumber)) {
    logBuffer.set(blockNumber, { transfers: [], swaps: [] });
    // Normally drained by block advance or the flush timer; this is the backstop
    // if the stream stalls mid-block.
    while (logBuffer.size > MAX_BUFFERED_BLOCKS) {
      const oldest = Math.min(...logBuffer.keys());
      flushBlock(oldest);
      logBuffer.delete(oldest);
    }
  }
  return logBuffer.get(blockNumber);
}

function flushBlock(blockNumber) {
  const entry = logBuffer.get(blockNumber);
  logBuffer.delete(blockNumber);
  if (!entry || (!entry.transfers.length && !entry.swaps.length)) return;
  const stamp = timestampFor(blockNumber);
  const logs = [...entry.transfers, ...entry.swaps];
  const hash = logs[0]?.blockHash;
  if (!hash || logs.some(log => log.blockHash !== hash || hexNumber(log.blockNumber) !== blockNumber)) {
    recordGap({ from: blockNumber, to: blockNumber, reason: "conflicting partial stream hashes" }); return;
  }
  const known = headHeaders.get(blockNumber);
  if (known?.hash && known.hash !== hash) {
    // Logs from a branch the head stream already replaced; the HTTP path covers the canonical block.
    sampler.streamHashMismatches = (sampler.streamHashMismatches ?? 0) + 1;
    return;
  }
  const header = known || null;
  try {
    indexBlock(blockNumber, stamp, entry.transfers, entry.swaps, new Map(), header);
    sampler.streamBlocks += 1;
  } catch (error) {
    sampler.blocksFailed += 1;
    processing.last_error = `stream block ${blockNumber}: ${error.message}`;
    indexer.lastError = processing.last_error;
  }
}

function flushBlocksBelow(blockNumber) {
  for (const buffered of [...logBuffer.keys()].sort((a, b) => a - b)) {
    if (buffered < blockNumber) flushBlock(buffered);
  }
}

function scheduleLogFlush() {
  clearTimeout(logFlushTimer);
  logFlushTimer = setTimeout(() => {
    // Nothing newer arrived, so whatever is buffered is complete.
    for (const buffered of [...logBuffer.keys()].sort((a, b) => a - b)) flushBlock(buffered);
  }, LOG_FLUSH_MS);
}

// A reorg is announced by the same logs arriving with removed:true. Drop any
// tape rows at or above that height rather than leaving a stale trade standing.
function rollbackCanonicalFrom(blockNumber) {
  reorgEpoch += 1;
  const rollbackEpoch = reorgEpoch;
  history.reorg_pending = true;
  pendingFills = pendingFills.filter(fill => fill.block < blockNumber);
  const before = indexer.liveTape.length;
  indexer.liveTape = indexer.liveTape.filter(fill => (fill.block ?? 0) < blockNumber);
  indexer.largeTape = indexer.largeTape.filter(fill => (fill.block ?? 0) < blockNumber);
  for (const [id, fill] of accountingRows) if (fill.block >= blockNumber) accountingRows.delete(id);
  accountingRevision += 1;
  for (const [id, fill] of observedAnalyticsRows) if (fill.block >= blockNumber) observedAnalyticsRows.delete(id);
  // Proofs and metadata observed below the reorg height stay valid; only what
  // was learned at or above it is discarded (clearing everything left the stream
  // producing no V2/V3 rows until metadata re-resolved, 12 tokens per read).
  poolRegistry.forgetFrom(blockNumber);
  observedPoolIdentities.clear();
  for (const pool of poolRegistry.snapshot()) if (pool?.address) observedPoolIdentities.add(pool.address);
  confirmedPrices.clear();
  processing.last_block = null; processing.last_ts = null;
  verifyCache.clear();
  activePoolProofs.clear();
  marketSnapshot = null;
  latestRoundCache.clear();
  equityCache.clear();
  currentOracleEquity.clear();
  nativePools.clear();
  for (const [token, metadata] of tokenMetadata) if (Number.isSafeInteger(metadata?.observed_block) && metadata.observed_block >= blockNumber) tokenMetadata.delete(token);
  platform.snapshot = null;
  platform.balances = new Map();
  platform.supply = null;
  platform.metadata = new Map();
  platform.asOfBlock = null;
  platform.refreshedAt = null;
  platform.probe = "unprobed";
  forgetProcessedFrom(blockNumber);
  stockFlow.dropFromBlock(blockNumber);
  for (const number of logBuffer.keys()) if (number >= blockNumber) logBuffer.delete(number);
  rebuildDerivedState([...observedAnalyticsRows.values()]);
  reorgPending = reorgPending.then(async () => {
    // The worker orphans on its own connection after every earlier write commits.
    if (captureWriter) await captureWriter.orphanFrom(blockNumber); else captureStore?.orphanFrom(blockNumber);
    observationWorker?.postMessage({ invalidate: true });
  }).catch(error => {
    captureError = `reorg persistence failed: ${error.message}`;
    console.error(`${captureError}; exiting so a supervisor restarts from durable state`);
    // Never keep serving canonical claims after a failed rollback, and never
    // linger as a half-stopped zombie: exit non-zero so the process is restarted.
    void shutdown(1);
    throw error;
  });
  reorgPending.then(() => { if (rollbackEpoch === reorgEpoch) { history.reorg_pending = false; historyRefreshAt = 0; } }, () => {});
  historyRefreshAt = 0;
  schedulePersist();
  return before - indexer.liveTape.length;
}

// A reorged block announces itself with one removed:true copy of EVERY log it
// held; only the first copy per (height, hash) needs a rollback.
const handledRemovals = new Map();
function dropReorgedBlock(blockNumber) {
  sampler.logsRemoved += 1;
  const dropped = rollbackCanonicalFrom(blockNumber);
  logBuffer.delete(blockNumber);
  if (dropped > 0) {
    sampler.reorgs += 1;
    broadcast({ type: "reorg", data: { block: blockNumber, dropped } });
  }
}

function onStreamLog(log) {
  const blockNumber = hexNumber(log.blockNumber);
  if (blockNumber === null) return;
  sampler.logsReceived += 1;
  if (log.removed) {
    const key = `${blockNumber}:${String(log.blockHash || "").toLowerCase()}`;
    if (handledRemovals.has(key)) { sampler.removedLogsCoalesced = (sampler.removedLogsCoalesced ?? 0) + 1; return; }
    handledRemovals.set(key, Date.now());
    while (handledRemovals.size > 1_000) handledRemovals.delete(handledRemovals.keys().next().value);
    dropReorgedBlock(blockNumber);
    return;
  }

  const topic = log.topics?.[0];
  const entry = bufferFor(blockNumber);
  if (entry.transfers.length + entry.swaps.length >= MAX_LOGS_PER_BLOCK) {
    sampler.logsDropped += 1;
  } else if (topic === TRANSFER_TOPIC) entry.transfers.push(log);
  else if (supportedSwap(log)) entry.swaps.push(log);

  if (streamBlock === null || blockNumber > streamBlock) {
    streamBlock = blockNumber;
    flushBlocksBelow(blockNumber);
  }
  scheduleLogFlush();
}

// Head tracking is push-based and costs no HTTP budget, so chain head, hash and
// lag stay accurate even while the log sampler is backing off.
function observeHead(head) {
  const blockNumber = hexNumber(head.number);
  if (blockNumber === null) return;
  if (indexer.lastBlock !== null) {
    if (head.hash && headHeaders.get(blockNumber)?.hash && head.hash !== headHeaders.get(blockNumber).hash) {
      sampler.reorgs += 1;
      rollbackCanonicalFrom(blockNumber);
    } else if (blockNumber === indexer.lastBlock + 1 && head.parentHash && indexer.lastHash && head.parentHash !== indexer.lastHash) {
      sampler.reorgs += 1;
      rollbackCanonicalFrom(Math.max(0, blockNumber - 1));
    }
  }
  // The heights between the durable cursor restored at boot and the first live
  // head were never observed; they are a gap, not silently skipped.
  if (bootCursorBlock !== null) {
    if (blockNumber > bootCursorBlock + 1) recordGap({ from: bootCursorBlock + 1, to: blockNumber - 1,
      reason: HISTORY_ARCHIVE ? "server offline; awaiting archive backfill" : "server offline; not recoverable without an archive RPC" });
    bootCursorBlock = null;
  }
  sampler.headsSeen += observedHead === null ? 1 : Math.max(1, blockNumber - observedHead);
  observedHead = Math.max(observedHead ?? blockNumber, blockNumber);
  if (indexer.lastBlock !== null && blockNumber < indexer.lastBlock) return;
  indexer.lastBlock = blockNumber;
  indexer.lastHash = head.hash ?? null;
  indexer.lastHeadAt = Date.now();
  sampler.pendingBlock = blockNumber;
  // Logs carry no timestamp, so the head stream supplies it.
  if (head.timestamp) {
    const ts = hexNumber(head.timestamp);
    observeBlockTime(blockNumber, ts);
    headTimestamps.set(blockNumber, ts);
    headHeaders.set(blockNumber, {
      number: head.number,
      hash: head.hash ?? null,
      parentHash: head.parentHash ?? null,
      timestamp: head.timestamp,
    });
    if (headTimestamps.size > 5_000) {
      for (const known of headTimestamps.keys()) {
        if (known < blockNumber - 2_000) {
          headTimestamps.delete(known);
          headHeaders.delete(known);
        }
      }
    }
  }
  if (head.timestamp) sampler.pendingTimestamp = hexNumber(head.timestamp);
  broadcastStatus();
}

// The provider's log subscription is delivered from a fixed offset in the past
// -- measured at 1,239 blocks (~124s) behind the head, holding roughly constant
// while streaming at full chain rate. Coverage is complete but the tape would
// show two-minute-old trades beside a head lag of 0.0s.
//
// So the two sources are combined: HTTP reads the newest blocks for freshness,
// the stream fills in everything behind it for completeness, and `processedBlocks`
// keeps a block from being indexed twice. HTTP alone cannot keep up with a
// 10 block/s chain on this budget, which is exactly why the stream is still the
// source of record.
async function headTrackerLoop() {
  if (headTrackerRunning || RPC_DISABLED || !HEAD_TRACKER) return;
  headTrackerRunning = true;
  try {
    while (!stopping && indexer.ingest === "log-subscription") {
      if (capturePaused()) { await sleep(1000); continue; }
      const head = indexer.lastBlock;
      if (head === null) { await sleep(500); continue; }
      // Stay a couple of blocks back so the node has the logs indexed.
      const target = head - HEAD_TRACKER_OFFSET;
      const lag = streamBlock === null ? Infinity : head - streamBlock;
      // The stream wins blocks it is close to anyway; a pinned HTTP fetch then only spends budget.
      if (lag <= HEAD_TRACKER_MIN_LAG) { sampler.headTrackerIdle = (sampler.headTrackerIdle ?? 0) + 1; await sleep(Math.max(250, limiter.intervalMs)); continue; }
      const known = headHeaders.get(target);
      if (known?.hash && captureStore?.blockEvidence(known.hash).coverage === "full_logs") { await sleep(Math.max(100, limiter.intervalMs)); continue; }
      try {
        const knownHash = headHeaders.get(target)?.hash ?? null;
        const fetched = await fetchBlockLogs(target, knownHash);
        if (fetched.status !== "ok") {
          // Orphaned or mismatched under a pinned fetch. Not marked processed, per
          // the rule above: the stream remains the source of record.
          sampler.pinnedFetchRejected = (sampler.pinnedFetchRejected ?? 0) + 1;
          await sleep(Math.max(100, limiter.intervalMs));
          continue;
        }
        const { transferLogs, swapLogs, senderByTx, block } = fetched;
        const exactTs = hexNumber(block?.timestamp);
        const stamp = exactTs === null ? timestampFor(target) : { ts: exactTs, estimated: false };
        await indexFetchedBlock(target, fetched);
        sampler.headTrackedBlocks += 1;
      } catch (error) {
        if (isRateLimit(error)) { sampler.rateLimited += 1; widenBudget(); }
        else sampler.blocksFailed += 1;
        processing.verification_error = `block verification: ${error.message}`;
        // Do not mark a failed fetch as processed: the stream remains the
        // source of record and must still be allowed to commit this block.
      }
    }
  } finally {
    headTrackerRunning = false;
  }
}

async function samplerLoop() {
  if (sampler.running) return;
  sampler.running = true;
  while (!stopping && !RPC_DISABLED && indexer.ingest !== "log-subscription") {
    if (capturePaused()) { await sleep(1000); continue; }
    // Follow the head from whichever source reports it (websocket newHeads or
    // HTTP polling). A push-only pendingBlock went stale after a refused log
    // subscription and froze the tape for two hours with no error counted.
    const head = indexer.lastBlock;
    if (head === null) { await sleep(500); continue; }
    const newest = head - HEAD_TRACKER_OFFSET;
    const next = sampler.lastIndexedBlock === null ? newest : sampler.lastIndexedBlock + 1;
    const target = newest - next > SAMPLER_MAX_BACKLOG ? newest : next;
    if (target > next && sampler.lastIndexedBlock !== null) recordGap({ from: next, to: target - 1, reason: "HTTP sampler jumped to the head (budget cannot keep up)" });
    if (target <= (sampler.lastIndexedBlock ?? -1) || target > newest) {
      await sleep(Math.max(200, limiter.intervalMs));
      continue;
    }
    try {
      const fetched = await fetchBlockLogs(target);
      const { transferLogs, swapLogs, senderByTx, block } = fetched;
      const exactTs = hexNumber(block?.timestamp);
      const stamp = exactTs === null
        ? { ts: sampler.pendingTimestamp ?? Math.floor(Date.now() / 1_000), estimated: exactTs === null }
        : { ts: exactTs, estimated: false };
      await indexFetchedBlock(target, fetched);
      // indexBlock returns early for a block it already holds; the sampler must
      // still move past it or it would spin on the same block forever.
      sampler.lastIndexedBlock = Math.max(sampler.lastIndexedBlock ?? -1, target);
      indexer.lastError = limiter.intervalMs > MIN_RPC_INTERVAL_MS
        ? `throttled by ${indexer.endpoint}; sampling every ${limiter.intervalMs}ms`
        : null;
    } catch (error) {
      if (isRateLimit(error)) {
        sampler.rateLimited += 1;
        widenBudget();
        indexer.lastError = `rate limited by ${indexer.endpoint}; sampling every ${limiter.intervalMs}ms`;
      } else {
        sampler.blocksFailed += 1;
        indexer.lastError = error.message;
      }
      recordGap({ from: target, to: target, reason: `HTTP sampler failed: ${String(error.message).slice(0, 120)}` });
      sampler.lastIndexedBlock = target;
    }
    broadcastStatus();
  }
  sampler.running = false;
}

async function pollHead() {
  try {
    const blockNumber = hexNumber(await rpc("eth_blockNumber"));
    if (blockNumber === null) return;
    indexer.mode = "polling";
    indexer.transport = "http polling";
    observeHead({ number: `0x${blockNumber.toString(16)}` });
  } catch (error) {
    if (isRateLimit(error)) { sampler.rateLimited += 1; widenBudget(); }
    indexer.lastError = error.message;
    if (indexer.mode !== "live") indexer.mode = "offline";
  }
}

function startPolling() {
  if (pollTimer || RPC_DISABLED) return;
  pollHead();
  pollTimer = setInterval(pollHead, POLL_MS);
}

const UPSTREAM_SILENCE_MS = Math.max(5_000, Number(process.env.UPSTREAM_SILENCE_MS || 30_000));
function connectUpstream() {
  if (!RPC_WS_URL || RPC_DISABLED) {
    startPolling();
    return;
  }
  clearTimeout(reconnectTimer);
  try {
    upstreamSocket = new WebSocket(RPC_WS_URL);
  } catch (error) {
    indexer.lastError = error.message;
    startPolling();
    return;
  }
  const subscribeId = ++rpcId;
  let logSubscribeId = ++rpcId;
  let headSubscription = null;
  let logSubscription = null;
  let resubscribeTimer = null;
  let resubscribeDelay = LOG_RESUBSCRIBE_MS;
  const requestLogSubscription = () => {
    if (upstreamSocket.readyState !== WebSocket.OPEN) return;
    logSubscribeId = ++rpcId;
    upstreamSocket.send(JSON.stringify({
      jsonrpc: "2.0",
      id: logSubscribeId,
      method: "eth_subscribe",
      params: ["logs", { topics: [[TRANSFER_TOPIC, ...Object.keys(SWAP_TOPICS)]] }],
    }));
  };
  upstreamSocket.addEventListener("open", () => {
    upstreamSocket.send(JSON.stringify({ jsonrpc: "2.0", id: subscribeId, method: "eth_subscribe", params: ["newHeads"] }));
    if (LOG_STREAM) requestLogSubscription();
  });
  // newHeads arrives ~10x per second; UPSTREAM_SILENCE_MS without any message
  // means a half-open socket or a provider that silently stopped sending. Close
  // it so the normal reconnect path runs (close/error alone never fired then).
  const socketForWatch = upstreamSocket;
  let lastUpstreamMessageAt = Date.now();
  const watchdog = setInterval(() => {
    if (socketForWatch !== upstreamSocket || socketForWatch.readyState === WebSocket.CLOSED) { clearInterval(watchdog); return; }
    if (Date.now() - lastUpstreamMessageAt > UPSTREAM_SILENCE_MS) {
      clearInterval(watchdog);
      sampler.upstreamSilences = (sampler.upstreamSilences ?? 0) + 1;
      indexer.lastError = `upstream websocket silent for ${Math.round(UPSTREAM_SILENCE_MS / 1000)}s; reconnecting`;
      try { socketForWatch.close(); } catch { /* reconnect runs below regardless */ }
      reconnect();
    }
  }, Math.min(5_000, UPSTREAM_SILENCE_MS));
  watchdog.unref?.();
  upstreamSocket.addEventListener("message", (event) => {
    lastUpstreamMessageAt = Date.now();
    try {
      const message = JSON.parse(String(event.data));
      if (message.id === subscribeId && message.result) {
        headSubscription = message.result;
        indexer.mode = "live";
        indexer.transport = "websocket";
        if (pollTimer) { clearInterval(pollTimer); pollTimer = null; }
        console.log(`RPC websocket subscribed to newHeads: ${shortEndpoint(RPC_WS_URL)}`);
      } else if (message.id === logSubscribeId) {
        if (message.result) {
          logSubscription = message.result;
          indexer.ingest = "log-subscription";
          indexer.transport = "websocket (logs)";
          clearTimeout(resubscribeTimer);
          resubscribeDelay = LOG_RESUBSCRIBE_MS;
          console.log("RPC websocket subscribed to logs: partial observations; HTTP confirms block coverage");
          headTrackerLoop();
          if (gapStart !== null) {
            const from = gapStart + 1;
            const to = indexer.lastBlock ?? gapStart;
            gapStart = null;
            if (to >= from) backfillGap(from, to);
          }
        } else {
          // The endpoint refused the subscription, so fall back to sampling.
          indexer.ingest = "http-sampler";
          indexer.lastError = `log subscription refused: ${message.error?.message || "unknown"}`;
          console.warn(`${indexer.lastError}; falling back to HTTP sampling, retrying the subscription in ${Math.round(resubscribeDelay / 1000)}s`);
          samplerLoop();
          sampler.logResubscribeAttempts = (sampler.logResubscribeAttempts ?? 0) + 1;
          clearTimeout(resubscribeTimer);
          resubscribeTimer = setTimeout(requestLogSubscription, resubscribeDelay);
          resubscribeDelay = Math.min(resubscribeDelay * 2, LOG_RESUBSCRIBE_MAX_MS);
        }
      } else if (message.method === "eth_subscription" && message.params?.result) {
        const subscription = message.params.subscription;
        if (subscription === logSubscription) onStreamLog(message.params.result);
        else observeHead(message.params.result);
      }
    } catch (error) {
      indexer.lastError = `websocket message: ${error.message}`;
    }
  });
  let reconnected = false;
  const reconnect = () => {
    if (RPC_DISABLED || stopping || reconnected) return;
    reconnected = true;
    clearInterval(watchdog);
    if (logSubscription && gapStart === null) {
      // Everything after the last block we streamed is potentially missing.
      gapStart = streamBlock ?? indexer.lastBlock;
      sampler.streamDrops += 1;
    }
    logSubscription = null;
    clearTimeout(resubscribeTimer);
    indexer.mode = "polling";
    indexer.lastError = "upstream websocket disconnected; HTTP polling active";
    startPolling();
    clearTimeout(reconnectTimer);
    reconnectTimer = setTimeout(connectUpstream, 5_000);
  };
  upstreamSocket.addEventListener("error", reconnect, { once: true });
  upstreamSocket.addEventListener("close", reconnect, { once: true });
}

// Oracle reference for tokenized equities: event-time round with provenance and
// staleness. Cheap by construction: only tokens with a feed AND a passing
// contract probe (<=33 tokens), and the event-time round is usually the cached
// latest round, so this is normally zero RPC calls per fill.
async function enrichWithOracle(fill) {
  if (!feedRegistry.size || !fill?.token || !fill.symbol) return;
  const epoch = reorgEpoch;
  const identity = issuerIdentityFor(fill.token);
  if (!identity) { fill.oracle = { available: false, reason: "issuer-unverified" }; return; }
  const base = identity.symbol.toUpperCase();
  if (!feedRegistry.byBase.has(base)) return;
  if (!fill.block_hash || !Number.isSafeInteger(fill.block)) return;
  const eventRpc = (method, params) => method === "eth_call" ? rpc(method, [params[0], `0x${fill.block.toString(16)}`]) : rpc(method, params);
  const joined = await feedForToken(eventRpc, feedRegistry, fill.token, base, new Map(), identity);
  if (joined.probe) { equityCache.set(fill.token, joined.probe); evictOldest(equityCache, 10_000); }
  if (rememberVerifiedIssuer(fill.token, tokenMetadata.get(fill.token), joined.probe, fill.block ?? null)) {
    // The fill was recorded before this asynchronous probe completed.
    rebuildDerivedState([...observedAnalyticsRows.values()]);
  }
  fill.equity_probe = joined.probe
    ? { equity: joined.probe.equity, ui_multiplier: joined.probe.ui_multiplier_text ?? null, paused: joined.probe.oracle_paused ?? null }
    : null;
  if (!issuerIdentityFor(fill.token)) { fill.oracle = { available: false, reason: "issuer-unverified" }; return; }
  if (!joined.feed) { oracleStats.not_equity += 1; fill.oracle = { kind: "oracle", available: false, reason: joined.reason }; return; }
  const feed = joined.feed;
  const now = Math.floor(Date.now() / 1_000);
  const ts = Number(fill.ts) || now;
  // Served from the batched refresh; a single-call fallback only if a fill
  // arrives before the first refresh has landed.
  let cached = null;
  if (!cached || now - cached.readAt > 180) {
    cached = { round: await readLatestRound(eventRpc, feed.proxy), readAt: now };
  }
  let found;
  if (cached.round && cached.round.updatedAt <= BigInt(ts) && BigInt(ts) - cached.round.updatedAt <= BigInt(feed.heartbeat)) {
    found = { round: cached.round, reason: "ok", steps: 0 };
  } else {
    const minute = Math.floor(Date.now() / 60_000);
    if (oracleWalk.windowStart !== minute) { oracleWalk.windowStart = minute; oracleWalk.used = 0; }
    if (oracleWalk.used >= ORACLE_WALKS_PER_MINUTE) {
      oracleStats.walk_skipped += 1;
      found = { round: null, reason: "walk-budget", steps: 0 };
    } else {
      oracleWalk.used += 1;
      found = await findRoundAt(eventRpc, feed, ts, { cache: new Map(), maxSteps: 24 });
      while (roundCache.size > 4_000) roundCache.delete(roundCache.keys().next().value);
    }
  }
  if (!found.round) { oracleStats.no_round += 1; fill.oracle = { kind: "oracle", available: false, reason: found.reason, feed: feed.name, proxy: feed.proxy }; return; }
  const observation = oracleObservation(found.round, feed, { now, asOfBlockHash: fill.block_hash ?? null, eventTime: true });
  if (!observation) { oracleStats.no_round += 1; return; }
  if (observation.stale) oracleStats.stale += 1;
  oracleStats.enriched += 1;
  const header = await rpc("eth_getBlockByNumber", [`0x${fill.block.toString(16)}`, false]);
  if (stopping || epoch !== reorgEpoch || header?.hash !== fill.block_hash) return;
  fill.oracle = { available: true, ...observation, walk_steps: found.steps };
  // Divergence between execution and oracle reference, for outlier review.
  if (Number.isFinite(fill.price) && fill.price > 0 && observation.usd_approx > 0) {
    fill.oracle.execution_vs_oracle_pct = ((fill.price - observation.usd_approx) / observation.usd_approx) * 100;
  }
}

// One batched request refreshes every feed's latest round (33 calls -> 1 slot)
// instead of a single-call read per feed per minute from the enrichment path.
let marketRefreshRunning = false;
async function refreshLatestRounds() {
  if (RPC_DISABLED || marketRefreshRunning) return;
  marketRefreshRunning = true;
  const epoch = reorgEpoch;
  try {
    const feeds = ORACLE_ENABLED ? [...feedRegistry.byProxy.values()] : [];
    const balanceReads = balanceCalls(platform.contracts, platform.assets);
    const stocks = officialStocks.values().filter(entry => issuerIdentityFor(entry.address) && ORACLE_ENABLED && feedRegistry.byBase.has(entry.symbol.toUpperCase()));
    const { value, snapshot } = await readBlockSnapshot(rpc, async (_pinned, header) => {
      const feedCalls = feeds.map(feed => ({ method: "eth_call", params: [{ to: feed.proxy, data: "0xfeaf968c" }, header.number] }));
      const calls = [...feedCalls, ...balanceReads.map(call => ({ method: call.method, params: [call.params[0], header.number] }))];
      const results = await rpcBatch(calls);
      const stateCalls = stocks.flatMap(entry => [
        { method: "eth_call", params: [{ to: entry.address, data: "0xa60bf13d" }, header.number] },
        { method: "eth_call", params: [{ to: entry.address, data: "0x7706ba52" }, header.number] },
      ]);
      const stockStates = await rpcBatch(stateCalls, RPC_HTTP_URL, { allowPartial: true });
      const metadata = await resolveTokenMetadataBatch(platform.assets, header);
      return { stockStates, rounds: results.slice(0, feeds.length), balances: readBalances(balanceReads, results.slice(feeds.length)), metadata };
    }, SNAPSHOT_POLICY);
    if (stopping || epoch !== reorgEpoch) return;
    const now = Math.floor(Date.now() / 1000);
    currentOracleEquity.clear();
    stocks.forEach((entry, i) => {
      const [multiplier, paused] = value.stockStates.slice(i * 2, i * 2 + 2);
      const word = value => typeof value === "string" && /^0x[0-9a-f]{64}$/i.test(value);
      if (word(multiplier) && word(paused) && BigInt(multiplier) > 0n && BigInt(paused) <= 1n) {
        currentOracleEquity.set(entry.address, { equity: true, oracle_paused: BigInt(paused) === 1n });
      }
    });
    latestRoundCache.clear();
    feeds.forEach((feed, index) => {
      const hex = value.rounds[index];
      latestRoundCache.set(feed.proxy, { round: typeof hex === "string" && hex !== "0x" ? decodeRoundHex(hex) : null, readAt: now, snapshot });
    });
    platform.balances = value.balances.balances;
    platform.supply = value.balances.supply;
    platform.metadata = value.metadata;
    platform.asOfBlock = snapshot.block_number;
    platform.snapshot = snapshot;
    platform.refreshedAt = now;
    platform.probe = "live";
    platform.error = null;
    marketSnapshot = snapshot;
    if (indexer.lastError?.startsWith("market snapshot:")) indexer.lastError = null;
  } catch (error) {
    platform.error = error.message;
    platform.probe = "error";
    indexer.lastError = `market snapshot: ${error.message}`;
  } finally { marketRefreshRunning = false; }
}

// One address -> one verify/v1 verdict. Cached 60 s. A never-seen address needs
// live metadata + contract probes; when the global probe budget is spent the
// verdict is composed from held facts only and says so in `probe`.
// Where a token traded in this window, by pool id (a route counts as one entry
// listing every pool it crossed). Volume split and price disagreement across
// pools are what a due-diligence reader needs beside the verdict.
function poolsFor(token) {
  const stat = analytics.tokens.get(token);
  const pools = stat?.pools ? [...stat.pools].map(([pool_id, entry]) => ({ pool_id, ...entry })) : [];
  const total = pools.some((pool) => pool.usd === null) ? null : pools.reduce((sum, pool) => sum + pool.usd, 0);
  pools.sort((left, right) => right.known_usd - left.known_usd);
  const prices = pools.map((pool) => pool.last_price).filter((price) => Number.isFinite(price) && price > 0);
  return {
    count: pools.length,
    window_usd: total === null ? null : +total.toFixed(2),
    dominant_share_pct: total > 0 ? +(100 * pools[0].usd / total).toFixed(1) : null,
    price_spread_pct: prices.length > 1 ? +((Math.max(...prices) / Math.min(...prices) - 1) * 100).toFixed(2) : null,
    listed: pools.slice(0, 8).map((pool) => ({
      pool_id: pool.pool_id,
      venue: pool.venue,
      hops: pool.pool_id.includes("+") ? pool.pool_id.split("+").length : 1,
      trades: pool.trades,
      usd: pool.usd === null ? null : +pool.usd.toFixed(2),
      share_pct: total > 0 ? +(100 * pool.usd / total).toFixed(1) : null,
      last_price: pool.last_price,
      last_ts: pool.last_ts,
    })),
    note: "pools observed in this indexer's window from decoded swap legs; a route lists every pool it crossed",
  };
}

async function verifyToken(token) {
  const cached = verifyCache.get(token);
  if (cached && Date.now() - cached.at < 60_000 && (cached.verdict.verdict !== "verified-equity" || issuerIdentityFor(token))) return { ...cached.verdict, probe: "cached" };
  let probeMode = RPC_DISABLED ? "disabled" : "live";
  let verificationSnapshot = null;
  let metadata = tokenMetadata.get(token) ?? null;
  let joined = { feed: null, probe: equityCache.get(token) ?? null };
  const needsProbe = !RPC_DISABLED;
  if (needsProbe) {
    if (verifyProbeLimiter.take("global").ok) {
      verifyStats.live_probes += 1;
      const result = await readBlockSnapshot(rpc, async (pinned, header) => {
        const resolved = (await resolveTokenMetadataBatch([token], header)).get(token);
        const symbol = issuerIdentityFor(token)?.symbol ?? resolved?.symbol ?? null;
        const freshEquity = new Map();
        const identity = symbol && feedRegistry.byBase.has(String(symbol).toUpperCase())
          ? await feedForToken(pinned, feedRegistry, token, symbol, freshEquity, issuerIdentityFor(token))
          : { feed: null, probe: await probeEquityToken(pinned, token, freshEquity) };
        return { metadata: resolved, joined: identity };
      }, SNAPSHOT_POLICY);
      verificationSnapshot = result.snapshot;
      metadata = result.value.metadata;
      joined = result.value.joined;
      if (metadata?.resolved) rememberMetadata(token, metadata);
      if (joined.probe) { equityCache.set(token, joined.probe); evictOldest(equityCache, 10_000); }
    } else {
      verifyStats.probes_skipped_budget += 1;
      probeMode = "skipped-budget";
    }
  } else if (!RPC_DISABLED && metadata?.symbol && feedRegistry.byBase.has(String(metadata.symbol).toUpperCase()) && joined.probe?.equity) {
    joined = { ...joined, feed: feedRegistry.byBase.get(String(metadata.symbol).toUpperCase()) };
  }
  const symbol = metadata?.symbol ?? null;
  if (joined.probe?.equity && metadata?.resolved && symbol) {
    rememberVerifiedIssuer(token, metadata, joined.probe, indexer.lastBlock ?? null);
  }
  let oracle = null;
  if (joined.feed && issuerIdentityFor(token)) {
    const latest = latestRoundCache.get(joined.feed.proxy)?.round ?? null;
    oracle = latest ? oracleObservation(latest, joined.feed, { now: Math.floor(Date.now() / 1_000), asOfBlockHash: marketSnapshot?.block_hash ?? null }) : null;
  }
  const stat = analytics.tokens.get(token);
  const verdict = {
    schema: VERIFY_SCHEMA,
    ...composeVerdict({
      token, metadata, issuer: issuerIdentityFor(token), equity: joined.probe ?? null, feed: joined.feed ?? null, oracle,
      collision: symbol ? collisionFor(token, symbol, { includeSelf: true }) : null,
      anchor: trustedAnchor(TRUSTED_ANCHORS, token, metadata),
      mark: markFor(token),
      canonicality: stat ? canonicality(sampler.lastIndexedBlock ?? 0, finality.watermarks) : "unconfirmed",
      seen: Boolean(stat),
    }),
    generated_at: Math.floor(Date.now() / 1_000),
    snapshot: verificationSnapshot,
    oracle_snapshot: marketSnapshot,
    cache_ttl_seconds: 60,
    probe: probeMode,
    pools: poolsFor(token),
  };
  if (probeMode !== "skipped-budget") {
    verifyCache.set(token, { verdict, at: Date.now() });
    if (verifyCache.size > 2_000) verifyCache.delete(verifyCache.keys().next().value);
  }
  return verdict;
}

async function refreshFinality() {
  if (RPC_DISABLED) return;
  try {
    if (!finality.capabilities) finality.capabilities = await probeCapabilities(rpc);
    finality.watermarks = await readWatermarks(rpc, finality.capabilities);
    finality.refreshedAt = Date.now();
    await refreshLatestRounds();
  } catch (error) {
    indexer.lastError = `finality refresh: ${error.message}`;
  }
}

// One batched request: balanceOf(contract, asset) for every pair plus the
// platform token's totalSupply. A failed read stays null, never zero.
async function refreshPlatformBalances() { await refreshLatestRounds(); }

let restored = false;
async function startIndexer() {
  // Restore once. A retry after an RPC failure must not replay the durable
  // capture again (it re-ran the full evidence scan every 30 s while the RPC was down).
  if (!restored) {
    restored = true;
    await captureStorage?.start();
    if (!DEMO_MODE) await restoreState();
  }
  if (RPC_DISABLED) return;
  try {
    const chainId = hexNumber(await rpc("eth_chainId"));
    if (chainId !== EXPECTED_CHAIN_ID) throw new Error(`expected chain ${EXPECTED_CHAIN_ID}, RPC returned ${chainId}`);
    indexer.chainId = chainId;
    chainValidated = true;
    indexer.lastError = null;
    await refreshFinality();
    setInterval(refreshFinality, WATERMARK_REFRESH_MS).unref?.();
    refreshPlatformBalances();
    if (platform.contracts.size) setInterval(refreshPlatformBalances, PLATFORM_REFRESH_MS).unref?.();
    console.log(`capabilities: safe=${finality.capabilities?.safe_tag} finalized=${finality.capabilities?.finalized_tag} logsByBlockHash=${finality.capabilities?.logs_by_block_hash}`);
    historyTick();
    connectUpstream();
    if (!LOG_STREAM || !RPC_WS_URL) samplerLoop();
  } catch (error) {
    indexer.lastError = error.message;
    indexer.mode = "offline";
    console.warn(`RPC startup failed: ${error.message}`);
    if (!chainValidated) { setTimeout(startIndexer, 30000).unref(); return; }
    startPolling();
    samplerLoop();
  }
}

// Only the allowlisted browser files (http-surface.mjs PUBLIC_FILES + fonts/)
// are served; source, runtime/, docs, tests and node_modules never are.
async function serveStatic(pathname, response, request = null) {
  const name = publicFile(pathname, { root: ROOT });
  if (!name) { jsonResponse(response, { error: "not found" }, 404, request); return; }
  let body;
  try { body = await staticCache.get(name); }
  catch (error) { jsonResponse(response, { error: error.code === "ENOENT" ? "not found" : "read failed" }, error.code === "ENOENT" ? 404 : 500, request); return; }
  writePacked(request, response, body, {
    "cache-control": extname(name) === ".html" ? "no-cache" : "public, max-age=60",
    "content-type": MIME_TYPES[extname(name)] || "application/octet-stream",
  });
}

const LIVE_VIEWS = { tokens: tokensView, flow: flowView, radar: radarView };

// Read-only MCP endpoint for agents (POST /mcp): the same public data as /api,
// trimmed per tool (agent-tools.mjs, AGENT_API.md). No session, participant or
// Robinhood brokerage data is wired in; agents call Robinhood's own MCP directly.
const MCP_RATE_PER_MIN = Math.max(1, Number(process.env.MCP_RATE_PER_MIN || 60));
const MCP_WALLET_LOOKUPS_PER_MIN = Math.max(1, Number(process.env.MCP_WALLET_LOOKUPS_PER_MIN || 20));
const mcpClientLimiter = createLimiter({ capacity: MCP_RATE_PER_MIN, refillPerSecond: MCP_RATE_PER_MIN / 60 });
// A new address costs about four batched balanceOf reads on the public RPC; cached ones are free.
const mcpWalletLimiter = createLimiter({ capacity: MCP_WALLET_LOOKUPS_PER_MIN, refillPerSecond: MCP_WALLET_LOOKUPS_PER_MIN / 60 });
const mcpMemo = new Map();
function memoized(key, compute) {
  const hit = mcpMemo.get(key), nowMs = Date.now();
  if (hit && nowMs - hit.at < Math.max(API_CACHE_MS, 1)) return hit.value;
  const value = compute();
  mcpMemo.set(key, { at: nowMs, value });
  if (mcpMemo.size > 64) mcpMemo.delete(mcpMemo.keys().next().value);
  return value;
}
const liveCanonicality = (rows) => rows.map((row) => row.origin === "live-rpc" ? { ...row, canonicality: canonicality(row.block, finality.watermarks) } : row);
const agentTools = buildAgentTools({
  researchReport: () => readPublicResearch(process.env.MARKET_DESK_PUBLIC_RESEARCH || new URL("./runtime/research-public.json", import.meta.url)),
  status: () => statusPayload(true),
  stocks: () => memoized("stocks", () => stocksPayload()),
  stockTape: (source) => stockTapePayload(source),
  stockFlow: (hours) => memoized(`stocks-flow:${hours}`, () => stockFlow.view(undefined, { maxAgeSeconds: hours * 3600, quoteFor: token => stockQuotes.get(token)?.token_mid_usd ?? null })),
  stockPulse: (hours) => memoized(`stocks-pulse:${hours}`, () => stockPulse.view(undefined, { maxAgeSeconds: hours * 3600 })),
  stockFills: () => stockFlow.fills(),
  accountingFills: () => accountingRows.values(),
  tape: () => liveCanonicality([...indexer.liveTape].slice(0, MAX_TAPE)),
  large: () => liveCanonicality([...indexer.largeTape].sort((left, right) => right.ts - left.ts || right.block - left.block).slice(0, MAX_LARGE_TAPE)),
  observation: (options) => capturedObservation(options),
  accounting: () => accountingPayload(),
  tokenTrail: (token) => ({ ...buildTokenTrail(accountingRows.values(), token, { canonicalityFor: fill => canonicality(fill.block, finality.watermarks) }), generated_at: Math.floor(Date.now() / 1000) }),
  liveView: (view) => LIVE_VIEWS[view](),
  pools: () => ({ schema: "verified-pools/v1", scope: "observed reviewed deployments", pools: poolRegistry.snapshot(), coverage: statusPayload().coverage_dimensions.catalog }),
  marketSnapshot: () => ({ snapshot: marketSnapshot, coverage: statusPayload().coverage_dimensions.snapshot }),
  verify: (address) => verifyToken(address),
  holdings: (address) => {
    const cached = walletBalanceCache.get(address);
    if (!(cached && Date.now() - cached.at < 60_000) && !mcpWalletLimiter.take("global").ok) throw new Error("wallet lookup budget is used up for this minute; retry shortly");
    return walletBalances(address);
  },
  quoteFor: (token) => stockQuotes.get(token)?.token_mid_usd ?? null,
  candleQuoteTokens: () => new Set([...TRUSTED_ANCHORS.keys(), ...(WRAPPED_NATIVE ? [WRAPPED_NATIVE] : [])]),
  referenceTape: () => { if (DEMO_MODE) throw new Error("the reference feed is disabled in demo mode"); return referenceTape.read(); },
  hyperliquidTape: async () => {
    if (DEMO_MODE) throw new Error("Hyperliquid sources are disabled in demo mode");
    const tape = await hyperliquidTape.read();
    void hyperliquidVenue.refresh(tape.rows);
    return hyperliquidVenue.annotate(tape);
  },
  hyperliquidOverview: () => { if (DEMO_MODE) throw new Error("Hyperliquid sources are disabled in demo mode"); return hyperliquidFeed.read(); },
  forecast: () => { if (DEMO_MODE) throw new Error("Hyperliquid sources are disabled in demo mode"); return forecastFeed.read(); },
});
const handleMcp = createMcpHttpHandler({
  server: {
    tools: agentTools,
    serverInfo: { name: "robinhoodtrenches", version: "1.0.0" },
    instructions: "Read-only Robinhood Chain (chain 4663) market data: official stock tokens, swaps, flow, candles, wallets, token verification and Hyperliquid feeds. No keys, no orders. Call get_chain_status first to judge freshness. USD values from observed swaps are estimates. For the owner's Robinhood brokerage accounts and orders use Robinhood's own MCP, not this server.",
  },
  originAllowed: websocketOriginAllowed,
});

function stocksPayload({ discover = true } = {}) {
  if (discover) requestStockCatalogRefresh();
  const now = Math.floor(Date.now() / 1000);
  const payload = composeStocks({
    issuers: issuerRegistry.values(), authenticatedIssuers: officialStocks.values(), metadata: tokenMetadata, equity: equityCache,
    quoteFor: token => stockQuotes.get(token),
    hasOracleFeed: symbol => feedRegistry.byBase.has(String(symbol).toUpperCase()),
    oracleProbeFor: token => marketSnapshot && now - marketSnapshot.read_at <= 180 ? currentOracleEquity.get(token) : null,
    observations: tokensView({ limit: MAX_TRACKED_TOKENS }),
    poolsFor: (token) => analytics.tokens.get(token)?.pools.size ?? 0,
    intradayFor: (token) => analytics.intradayView(token, now),
    quoteMomentumFor: (token) => quoteMomentum(stockPulse.quoteSeries(token), now),
    activityEventsFor: (token) => stockPulse.activityCount(token, 3600, now),
    oracleFor: (symbol) => {
      const feed = feedRegistry.byBase.get(String(symbol).toUpperCase());
      const round = feed && latestRoundCache.get(feed.proxy)?.round;
      return round ? oracleObservation(round, feed, { now, asOfBlockHash: marketSnapshot?.block_hash ?? null }) : null;
    },
    now, headLive: indexer.mode === "live" || indexer.mode === "polling", observedSince: analytics.since,
    catalog: {
      source: "Robinhood official asset directory; exact chain/address membership",
      official: officialStocks.status(),
      state: RPC_DISABLED ? "disabled" : stockCatalog.running ? "checking" : stockCatalog.last_error ? "retrying" : stockCatalog.candidates.size ? "discovering" : "idle",
      snapshot: stockCatalog.snapshot,
      last_attempt_at: stockCatalog.last_attempt_at,
      chainlink_equity_feeds: feedRegistry.size,
      pending_candidates: stockCatalog.candidates.size,
      last_discovery_at: stockCatalog.last_success_at,
      discovery_error: stockCatalog.last_error,
    },
  });
  return {
    ...payload,
    quote_coverage: stockQuotes.status(),
    stock_buyers: composeStockBuyers({
      fills: [...observedAnalyticsRows.values()],
      isVerifiedStock: (token) => Boolean(issuerIdentityFor(token)),
      observedSince: analytics.since,
    }),
    market_snapshot: marketSnapshot,
    coverage_dimensions: currentCoverage(captureStore ? { ...captureStats(), writer: captureWriter?.stats(), storage: captureStorage?.snapshot() } : null),
  };
}

async function stockTapePayload(source = "reference") {
  const now = Math.floor(Date.now() / 1000);
  let options;
  if (source === "reference") {
    const report = DEMO_MODE ? {tape:[],stale:true,error:"External trades are unavailable in demo mode"} : await referenceTape.read();
    options={ fills:report.tape, issuers:officialStocks.values(), source, now,
      stale:report.stale, fetchedAt:report.fetched_at, error:report.error };
  } else {
    options={fills:indexer.liveTape.map(fill=>({...fill,canonicality:canonicality(fill.block,finality.watermarks)})),
      issuers:officialStocks.values(),source:"local",now,
      stale:RPC_DISABLED || !["live","polling"].includes(indexer.mode) || !processing.last_ts || now-processing.last_ts>30,
      fetchedAt:now};
  }
  // Only admitted stock rows cause reads; receipt evidence never becomes a fill.
  if(!RPC_DISABLED&&!stopping&&chainValidated)await stockActivity.refresh(composeStockTape(options).rows);
  // Pulse sees every admitted row; the response still carries the newest 100.
  const composed=composeStockTape({...options,activityFor:(fill,issuer)=>stockActivity.get(fill,issuer),limit:Infinity});
  stockPulse.ingestTape(composed.rows);
  return {...composed,rows:composed.rows.slice(0,100),activity_coverage:stockActivity.status()};
}
// Keeps the dashboard filling while no page is open. The reference feed caches upstream reads, so this costs one
// cached read plus at most eight receipt lookups per tick.
let stockPulseTimer=null;
async function collectStockPulse(){
  if(stopping)return;
  try{await stockTapePayload('reference');}catch{/* the next tick retries; the route reports feed errors itself */}
  if(!stopping){stockPulseTimer=setTimeout(collectStockPulse,STOCK_PULSE_COLLECT_MS);stockPulseTimer.unref?.();}
}

function dashboardPayload() {
  const accounting = accountingPayload();
  return {
    status: statusPayload(),
    live_activity: summarizeLiveActivity(indexer.liveTape, { nowSeconds: Math.floor(Date.now()/1000), retainedLimit: MAX_TAPE }),
    overview: DEMO_MODE ? fixtures.overview : accounting.overview,
    traders: DEMO_MODE ? fixtures.traders : accounting.traders,
    closed: DEMO_MODE ? fixtures.closed : accounting.closed,
    tokens: DEMO_MODE ? fixtures.tokens : tokensView(),
    flow: DEMO_MODE ? fixtures.flow : flowView(),
    radar: DEMO_MODE ? fixtures.radar : radarView(),
    tape: [...indexer.liveTape, ...(DEMO_MODE ? fixtures.tape : [])].slice(0, MAX_TAPE),
    large: indexer.largeTape,
  };
}

const server = createServer((request, response) => {
  handleRequest(request, response).catch(error => {
    httpErrors.handled += 1;
    httpErrors.last = String(error?.message || error).slice(0, 200);
    console.error(`request failed: ${request.method} ${String(request.url).slice(0, 200)}: ${error?.stack || error}`);
    if (!response.headersSent) jsonResponse(response, { error: "internal error" }, 500, request);
    else response.destroy();
  });
});

async function handleRequest(request, response) {
  // The path never depends on the Host header; a hostile Host must not make URL parsing throw.
  const url = new URL(request.url || "/", "http://localhost");
  if (url.pathname.startsWith("/api/")) {
    const allowed = apiLimiter.take(clientKey(request));
    if (!allowed.ok) {
      response.writeHead(429, { ...SECURITY_HEADERS, "retry-after": String(allowed.retryAfterSeconds), "content-type": "application/json; charset=utf-8", "cache-control": "no-store" });
      response.end(JSON.stringify({ error: "rate limited", retry_after_seconds: allowed.retryAfterSeconds }));
      return;
    }
  }
  if (url.pathname === "/mcp") {
    const allowed = mcpClientLimiter.take(clientKey(request));
    if (!allowed.ok) {
      response.writeHead(429, { ...SECURITY_HEADERS, "retry-after": String(allowed.retryAfterSeconds), "content-type": "application/json; charset=utf-8", "cache-control": "no-store" });
      response.end(JSON.stringify({ jsonrpc: "2.0", id: null, error: { code: -32000, message: "rate limited", data: { retry_after_seconds: allowed.retryAfterSeconds } } }));
      return;
    }
    await handleMcp(request, (status, body, headers = {}) => {
      response.writeHead(status, { ...SECURITY_HEADERS, "cache-control": "no-store", ...(body === null ? {} : { "content-type": "application/json; charset=utf-8" }), ...headers });
      response.end(body === null ? undefined : JSON.stringify(body));
    });
    return;
  }
  if (await handleAccount(url, request, response)) return;
  if (request.method !== "GET") {
    jsonResponse(response, { error: "method not allowed" }, 405, request);
    return;
  }
  if (url.pathname === "/stocks" || url.pathname === "/stocks/") {
    await serveStatic("/stocks.html", response, request);
    return;
  }
  if (url.pathname === "/account" || url.pathname === "/account/") {
    await serveStatic("/account.html", response, request);
    return;
  }
  if (url.pathname === "/portfolio" || url.pathname === "/portfolio/") {
    await serveStatic("/portfolio.html", response, request);
    return;
  }
  if (url.pathname === "/hyperliquid" || url.pathname === "/hyperliquid/") {
    await serveStatic("/hyperliquid.html", response, request);
    return;
  }
  if (DEMO_MODE && url.pathname.startsWith("/api/hyperliquid/")) {
    jsonResponse(response, { error: "External Hyperliquid sources are disabled in demo mode", state: "unavailable", rows: [] }, 503, request);
    return;
  }
  if (url.pathname === "/api/hyperliquid/overview") {
    jsonResponse(response, await hyperliquidFeed.read(), 200, request);
    return;
  }
  if (url.pathname === "/api/hyperliquid/tape") {
    const tape = await hyperliquidTape.read();
    // Position effect from Hyperliquid's own fill record; the lookup runs in the background, budgeted.
    void hyperliquidVenue.refresh(tape.rows);
    jsonResponse(response, hyperliquidVenue.annotate(tape), 200, request);
    return;
  }
  if (url.pathname === "/api/hyperliquid/forecast") {
    jsonResponse(response, await forecastFeed.read(), 200, request);
    return;
  }
  if (url.pathname === "/api/reference-tape") {
    if (DEMO_MODE) { jsonResponse(response, { error: "External tape is disabled in demo mode", tape: [], stale: true }, 503, request); return; }
    try { jsonResponse(response, await referenceTape.read(), 200, request); }
    catch (error) { jsonResponse(response, { source: { name: "rhtrenches.com", url: "https://rhtrenches.com/" }, tape: [], stale: true, error: error.message }, 502, request); }
    return;
  }
  if (url.pathname === "/api/research-report") { jsonResponse(response, readPublicResearch(process.env.MARKET_DESK_PUBLIC_RESEARCH || new URL("./runtime/research-public.json", import.meta.url)), 200, request); return; }
  if (url.pathname === "/api/dashboard") { await cachedJson(request, response, "dashboard", dashboardPayload); return; }
  if (url.pathname === "/api/accounting") { await cachedJson(request, response, "accounting", accountingPayload); return; }
  if (url.pathname.startsWith('/api/token-trail/')) {
    const token = url.pathname.slice('/api/token-trail/'.length).toLowerCase();
    if (!/^0x[0-9a-f]{40}$/.test(token)) { jsonResponse(response, { error: 'invalid token address' }, 400, request); return; }
    const cached = tokenTrailCache.get(token);
    if (cached && Date.now() - cached.at < 15000) {
      jsonResponse(response, cached.value, 200, request); return;
    }
    // Each new address walks the accounting rows; the per-client API bucket above bounds how often.
    const value = { ...buildTokenTrail(accountingRows.values(), token, {
      canonicalityFor: fill => canonicality(fill.block, finality.watermarks),
    }), generated_at: Math.floor(Date.now() / 1000) };
    if (tokenTrailCache.size >= 20) tokenTrailCache.delete(tokenTrailCache.keys().next().value);
    tokenTrailCache.set(token, { at: Date.now(), value });
    jsonResponse(response, value, 200, request); return;
  }
  if (url.pathname === "/api/pools") { jsonResponse(response, { schema: "verified-pools/v1", scope: "observed reviewed deployments", pools: poolRegistry.snapshot(), coverage: statusPayload().coverage_dimensions.catalog }, 200, request); return; }
  if (url.pathname === "/api/market-snapshot") { jsonResponse(response, { snapshot: marketSnapshot, coverage: statusPayload().coverage_dimensions.snapshot }, 200, request); return; }
  if (url.pathname === "/api/stocks/tape") {
    const source = url.searchParams.get("source") || "reference";
    if (!["local", "reference"].includes(source)) { jsonResponse(response,{error:"Unknown stock tape source"},400,request); return; }
    try { jsonResponse(response,await stockTapePayload(source),200,request); }
    catch (error) { jsonResponse(response,{error:error.message},502,request); }
    return;
  }
  if (url.pathname === "/api/stocks/flow") {
    const hours = Number(url.searchParams.get("hours") || 24);
    if (!Number.isFinite(hours) || hours <= 0 || hours > 24) { jsonResponse(response, { error: "hours must be between 0 and 24" }, 400, request); return; }
    // Token amounts are priced per token only; a per-share midpoint is wrong by the corporate-action multiplier.
    await cachedJson(request, response, `stocks-flow:${hours}`, () => stockFlow.view(undefined, { maxAgeSeconds: hours * 3600, quoteFor: token => stockQuotes.get(token)?.token_mid_usd ?? null })); return;
  }
  if (url.pathname === "/api/stocks/pulse") {
    const hours = Number(url.searchParams.get("hours") || 24);
    if (!Number.isFinite(hours) || hours <= 0 || hours > 24) { jsonResponse(response, { error: "hours must be between 0 and 24" }, 400, request); return; }
    await cachedJson(request, response, `stocks-pulse:${hours}`, () => stockPulse.view(undefined, { maxAgeSeconds: hours * 3600 })); return;
  }
  if (url.pathname === "/api/stocks") {
    await cachedJson(request, response, "stocks", () => stocksPayload());
    return;
  }
  // Human pages: /verify (lookup) and /verify/0x... (rendered verdict). Same
  // limiter and composer as the API; no script; stylesheet is external.
  if (url.pathname === "/verify" || url.pathname.startsWith("/verify/")) {
    const client = verifyClientLimiter.take(clientKey(request));
    const html = (body, status = 200) => sendBody(request, response, Buffer.from(body), { "content-type": "text/html; charset=utf-8", "cache-control": "no-store" }, status);
    if (!client.ok) { html(renderLookupPage(`rate limited — retry in ${client.retryAfterSeconds}s`), 429); return; }
    const fromForm = url.pathname === "/verify" ? (url.searchParams.get("address") || "").trim().toLowerCase() : null;
    if (fromForm !== null) {
      if (!fromForm) { html(renderLookupPage()); return; }
      if (!/^0x[0-9a-f]{40}$/.test(fromForm)) { html(renderLookupPage("that is not a 20-byte hex address"), 400); return; }
      response.writeHead(302, { ...SECURITY_HEADERS, location: `/verify/${fromForm}` }); response.end(); return;
    }
    const m = url.pathname.match(/^\/verify\/(0x[0-9a-f]{40})$/i);
    if (!m) { html(renderLookupPage("expected /verify/0x<40 hex>"), 400); return; }
    try {
      const verdict = await verifyToken(m[1].toLowerCase());
      html(renderVerifyPage(verdict, { host: `http://${request.headers.host || `${HOST}:${PORT}`}` }));
    } catch (error) {
      html(renderLookupPage(`verification failed: ${error.message}`), 502);
    }
    return;
  }
  // GET /api/verify/0x...            one address  -> verify/v1
  // GET /api/verify?addresses=a,b     up to VERIFY_BATCH_MAX -> verify/v1-batch
  // GET /api/verify/0x.../badge.svg   embeddable <img> badge
  // Facts the indexer already holds are free; an address it has never seen
  // costs a live contract probe, which is what the global probe budget bounds.
  if (url.pathname === "/api/verify" || url.pathname.startsWith("/api/verify/")) {
    const client = verifyClientLimiter.take(clientKey(request));
    if (!client.ok) {
      verifyStats.rate_limited += 1;
      response.writeHead(429, { ...SECURITY_HEADERS, ...VERIFY_CORS, "retry-after": String(client.retryAfterSeconds), "content-type": "application/json; charset=utf-8", "cache-control": "no-store" });
      response.end(JSON.stringify({ error: "rate limited", retry_after_seconds: client.retryAfterSeconds }));
      return;
    }
    const badge = url.pathname.match(/^\/api\/verify\/(0x[0-9a-f]{40})\/badge\.svg$/i);
    const single = !badge && url.pathname.match(/^\/api\/verify\/(0x[0-9a-f]{40})$/i);
    const batchParam = url.pathname === "/api/verify" ? url.searchParams.get("addresses") : null;
    if (!badge && !single && batchParam === null) {
      jsonResponse(response, { error: "expected /api/verify/0x<40 hex>, /api/verify?addresses=a,b or /api/verify/0x<40 hex>/badge.svg" }, 400, request);
      return;
    }
    try {
      if (badge) {
        verifyStats.badges += 1;
        const verdict = await verifyToken(badge[1].toLowerCase());
        sendBody(request, response, Buffer.from(renderBadge({ symbol: verdict.symbol, verdict: verdict.verdict, tag: verdict.ticker?.tag })), {
          ...VERIFY_CORS, "content-type": "image/svg+xml; charset=utf-8", "cache-control": "public, max-age=60",
        });
        return;
      }
      if (single) {
        verifyStats.requests += 1;
        const verdict = await verifyToken(single[1].toLowerCase());
        sendBody(request, response, Buffer.from(JSON.stringify(verdict)), { ...VERIFY_CORS, "content-type": "application/json; charset=utf-8", "cache-control": "public, max-age=60", "x-ratelimit-remaining": String(client.remaining) });
        return;
      }
      const addresses = [...new Set(batchParam.split(",").map((a) => a.trim().toLowerCase()).filter(Boolean))];
      if (!addresses.length || addresses.length > VERIFY_BATCH_MAX || addresses.some((a) => !/^0x[0-9a-f]{40}$/.test(a))) {
        jsonResponse(response, { error: `addresses must be 1..${VERIFY_BATCH_MAX} valid 20-byte hex addresses` }, 400, request);
        return;
      }
      verifyStats.batch_requests += 1;
      const results = {};
      for (const address of addresses) results[address] = await verifyToken(address);
      sendBody(request, response, Buffer.from(JSON.stringify({ schema: `${VERIFY_SCHEMA}-batch`, generated_at: Math.floor(Date.now() / 1_000), results })), { ...VERIFY_CORS, "content-type": "application/json; charset=utf-8", "cache-control": "public, max-age=60" });
    } catch (error) {
      jsonResponse(response, { error: `verification failed: ${error.message}` }, 502, request);
    }
    return;
  }
  if (url.pathname === "/api/treasury") {
    jsonResponse(response, { ...composeTreasuryReport({
      contracts: platform.contracts, errors: platform.errors, assets: platform.assets, balances: platform.balances,
      supply: platform.supply, metadata: (asset) => platform.metadata?.get(asset) ?? null, blockNumber: platform.asOfBlock,
      probe: platform.probe, error: platform.error, refreshedAt: platform.refreshedAt,
    }), snapshot: platform.snapshot ?? null }, 200, request);
    return;
  }
  if (url.pathname === "/api/status" || url.pathname === "/api/health") {
    jsonResponse(response, statusPayload(true), 200, request);
    return;
  }
  // Large trades over a much longer window than the main tape can hold.
  // Canonicality is a property of NOW, not of index time: a row indexed as
  // "unconfirmed" becomes "safe" then "finalized" as the watermarks pass it.
  const withCanonicality = (rows) => rows.map((row) => row.origin === "live-rpc"
    ? { ...row, canonicality: canonicality(row.block, finality.watermarks) }
    : row);
  if (url.pathname === "/api/large") {
    await cachedJson(request, response, "large", () => withCanonicality([...indexer.largeTape]
      .sort((left, right) => right.ts - left.ts || right.block - left.block)
      .slice(0, MAX_LARGE_TAPE)));
    return;
  }
  if (url.pathname === "/api/tape") {
    await cachedJson(request, response, "tape", () => withCanonicality([...indexer.liveTape, ...(DEMO_MODE ? fixtures.tape : [])].slice(0, MAX_TAPE)));
    return;
  }
  if (url.pathname === '/api/tape-observation') {
    const range = url.searchParams.get('range') || '2m';
    if (!['2m', '12m', '1h', '24h'].includes(range)) { jsonResponse(response, { error: 'invalid chart range' }, 400, request); return; }
    const number = (name) => {
      const value = url.searchParams.get(name);
      return value === null || value === '' ? null : Number(value);
    };
    const minUsd = number('minUsd'), maxUsd = number('maxUsd'), minMcap = number('minMcap');
    if ([minUsd, maxUsd, minMcap].some((value) => value !== null && (!Number.isFinite(value) || value < 0))) {
      jsonResponse(response, { error: 'invalid numeric filter' }, 400, request); return;
    }
    try {
      const result = await capturedObservation({
        range, stocks: url.searchParams.get('stocks') === '1',
        side: ['all', 'buy', 'sell'].includes(url.searchParams.get('side')) ? url.searchParams.get('side') : 'all',
        clean: url.searchParams.get('clean') === '1', filter: (url.searchParams.get('filter') || '').slice(0, 80),
        minUsd, maxUsd, minMcap,
      });
      jsonResponse(response, result, 200, request);
    } catch (error) { jsonResponse(response, { error: error.message }, 503, request); }
    return;
  }
  if (url.pathname.startsWith("/api/trader/")) {
    const handle = safeDecode(url.pathname.slice("/api/trader/".length))?.toLowerCase();
    if (!handle) { jsonResponse(response, { error: "invalid trader handle" }, 400, request); return; }
    const trader = DEMO_MODE ? tradersByHandle.get(handle) : accountingPayload().traders.find(row => row.handle.toLowerCase() === handle || row.address.toLowerCase() === handle);
    jsonResponse(response, trader || { error: "trader not found" }, trader ? 200 : 404, request);
    return;
  }
  const fixtureName = url.pathname.match(/^\/api\/([a-z]+)$/)?.[1];
  if (fixtureName && Object.hasOwn(fixtures, fixtureName)) {
    const live = !DEMO_MODE ? LIVE_VIEWS[fixtureName] : null;
    const accounting = ["overview", "traders", "closed"].includes(fixtureName) && !DEMO_MODE ? accountingPayload()[fixtureName] : null;
    jsonResponse(response, live ? live() : accounting ?? fixtures[fixtureName], 200, request);
    return;
  }
  await serveStatic(url.pathname, response, request);
}

// A browser always sends Origin on a WebSocket upgrade; another site's page must not ride a visitor's connection.
function websocketOriginAllowed(request) {
  const origin = request.headers.origin;
  if (!origin) return true; // non-browser clients
  if (PUBLIC_ORIGIN) return origin === PUBLIC_ORIGIN;
  try { return new URL(origin).host === request.headers.host; } catch { return false; }
}
server.on("upgrade", (request, socket) => {
  let pathname = null;
  try { pathname = new URL(request.url || "/", "http://localhost").pathname; } catch {}
  if (pathname !== "/ws" || request.headers.upgrade?.toLowerCase() !== "websocket" || !request.headers["sec-websocket-key"]) {
    socket.end("HTTP/1.1 400 Bad Request\r\n\r\n");
    return;
  }
  if (!websocketOriginAllowed(request)) { socket.end("HTTP/1.1 403 Forbidden\r\n\r\n"); return; }
  if (sockets.size >= MAX_WEBSOCKETS) { socket.end("HTTP/1.1 503 Service Unavailable\r\nRetry-After: 30\r\n\r\n"); return; }
  const accept = createHash("sha1")
    .update(`${request.headers["sec-websocket-key"]}258EAFA5-E914-47DA-95CA-C5AB0DC85B11`)
    .digest("base64");
  socket.write([
    "HTTP/1.1 101 Switching Protocols",
    "Upgrade: websocket",
    "Connection: Upgrade",
    `Sec-WebSocket-Accept: ${accept}`,
    "\r\n",
  ].join("\r\n"));
  sockets.add(socket);
  socket.setNoDelay(true);
  sendBounded(socket,websocketFrame({ type: "hello", data: statusPayload() }));
  socket.on("data", (chunk) => {
    try { readClientFrames(socket, chunk); } catch { socket.destroy(); }
  });
  const heartbeat = setInterval(() => {
    if (socket.destroyed || !socket.writable) { clearInterval(heartbeat); return; }
    sendBounded(socket,controlFrame(0x9));
  }, 25_000);
  const drop = () => { clearInterval(heartbeat); sockets.delete(socket); };
  socket.on("close", drop);
  socket.on("end", drop);
  socket.on("error", drop);
});

// The listener starts only when this file is the entry point, so tests can
// import the ingest functions exported below without opening a port.
const IS_ENTRY_POINT = (() => {
  try { return Boolean(process.argv[1]) && realpathSync(process.argv[1]) === realpathSync(fileURLToPath(import.meta.url)); } catch { return false; }
})();
let officialCatalogTimer = null;
async function pollOfficialCatalog() {
  const updated = await refreshOfficialStocks();
  if (!stopping) {
    // On failure the registry's own backoff (60 s doubling to 30 min, Retry-After honoured) sets the next try.
    const retryAt = officialStocks.status().retry_at;
    officialCatalogTimer = setTimeout(pollOfficialCatalog, updated ? 4 * 60 * 1000 : Math.max(60 * 1000, retryAt ? retryAt * 1000 - Date.now() : 0));
    officialCatalogTimer.unref?.();
  }
}
if (IS_ENTRY_POINT) {
  const originError = originConfigError({ host: HOST, publicOrigin: PUBLIC_ORIGIN, allowInsecure: process.env.ALLOW_INSECURE_ORIGIN === "1" });
  if (originError) { console.error(`refusing to start: ${originError}`); process.exit(1); }
  if (PUBLIC_ORIGIN && !TRUST_PROXY) console.warn("PUBLIC_ORIGIN is set but TRUST_PROXY is not: behind a reverse proxy every visitor shares one rate-limit bucket (the proxy's address)");
  // One failed promise somewhere must not take the site down; it is logged and counted in /api/status.
  process.on("unhandledRejection", error => { httpErrors.unhandled_rejections += 1; console.error(`unhandled rejection: ${error?.stack || error}`); });
}
if (IS_ENTRY_POINT) server.listen(PORT, HOST, () => {
  console.log(`robinhoodtrenches live server: http://${HOST}:${PORT}`);
  console.log(RPC_DISABLED ? (DEMO_MODE ? "RPC disabled; serving explicit demo fixtures" : "RPC disabled; serving retained evidence") : `RPC: ${shortEndpoint(RPC_HTTP_URL)} (chain ${EXPECTED_CHAIN_ID})`);
  startIndexer();
  if (!RPC_DISABLED) {
    void pollOfficialCatalog();
    void pollStockQuotes();
    if (!DEMO_MODE) void collectStockPulse();
  }
});

let shuttingDown = null;
function shutdown(code = 0) {
  if (typeof code !== "number") code = 0; // signal handlers pass the signal name
  shuttingDown ??= runShutdown(code);
  return shuttingDown;
}
async function runShutdown(code) {
  stopping = true;
  shutdownController.abort();
  clearTimeout(officialCatalogTimer);
  clearTimeout(stockQuoteTimer);
  clearTimeout(stockPulseTimer);
  clearTimeout(referenceTimer);
  flushDroppedCapture();
  await stockActivity.close();
  await referenceTape.close?.();
  await captureStorage?.close();
  clearTimeout(historyTimer);
  clearInterval(pollTimer);
  clearTimeout(reconnectTimer);
  clearTimeout(persistTimer);
  clearTimeout(statusBroadcastTimer);
  clearTimeout(logFlushTimer);
  clearTimeout(fillFlushTimer);
  if (upstreamSocket?.readyState === WebSocket.OPEN) upstreamSocket.close();
  for (const socket of sockets) socket.destroy();
  const closed = new Promise(resolve => server.close(resolve));
  try {
    while (stockQuotes.status().refreshing || officialStocks.status().refreshing || history.running || headTrackerRunning || sampler.running || metadataRunning || marketRefreshRunning || stockCatalog.running || oracleEnrichments > 0) await sleep(25);
    await reorgPending.catch(() => {});
    await observationWorker?.terminate();
    await captureWriter?.close(); captureStore?.close(); await closed; process.exit(code);
  }
  catch (error) { console.error(`shutdown persistence failure: ${error.message}`); process.exit(1); }
}

process.on("SIGINT", () => shutdown(0));
process.on("SIGTERM", () => shutdown(0));

// Test seam: the pure ingest path and the metadata table it reads.
export { rebuildDerivedState, refreshOfficialStocks, refreshLatestRounds, refreshStockCatalog, stocksPayload, resolveTokenMetadataBatch, rpcBatch, indexBlock, dashboardPayload, tradesFromLogs, rememberMetadata, tokenMetadata, priceBook, sampler, SWAP_TOPICS, DECODER_VERSION, EXPECTED_CHAIN_ID };
