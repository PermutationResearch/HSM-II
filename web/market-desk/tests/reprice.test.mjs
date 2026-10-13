// The fill projection is rebuilt from raw events when the decoder version
// changes: rows written by the mis-pairing decoder are replaced by rows from
// the current one, fills whose block is gone are dropped, and the version is
// recorded so the rebuild is one-shot.
import assert from "node:assert/strict";
import { mkdtemp, rm } from "node:fs/promises";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { tmpdir } from "node:os";

process.env.RPC_DISABLED = "1";
process.env.RPC_WS_URL = "";
process.env.CAPTURE_DB_PATH = "";
process.env.ISSUER_REGISTRY_PATH = "";
const server = await import("../server.mjs");
const { CaptureStore } = await import("../capture-store.mjs");
const { repriceCapture, decimalsFromFill, metadataFromFills } = await import("../reprice.mjs");

const OZZY = "0xd85c0c5f5a81a1527bb90f225ceacfbcb590c7d9";
const USDG = "0x5fc5360d0400a0fd4f2af552add042d716f1d168";
const TX = "0x467f2fc5c8f64243dec966bea4cc4432b1c17a2e06b2900fbe48d056e3509f78";
const TRANSFER_TOPIC = "0xddf252ad1be2c89b69c2b068fc378daa952ba7f163c4a11628f55a4df523b3ef";

assert.equal(decimalsFromFill("46234387181186681453995", 46234.38718118), 18);
assert.equal(decimalsFromFill("1088301110", 1088.30111), 6);
assert.equal(decimalsFromFill("1000", 1), 3);
assert.equal(decimalsFromFill(null, 1), null);
assert.equal(decimalsFromFill("123", 0), null);
assert.equal(decimalsFromFill("1500", 1), null, "not a power of ten");

const receipt = JSON.parse(readFileSync(new URL("./fixtures/ozzy-sell-0x467f2fc5.receipt.json", import.meta.url), "utf8"));
const logs = receipt.logs.filter((log) => log.topics[0] === TRANSFER_TOPIC || server.SWAP_TOPICS[log.topics[0]]);
const blockNumber = Number(receipt.blockNumber);

// The row the previous decoder wrote for this transaction (capture DB, 2026-09-05).
const wrongFill = {
  id: `${TX}:0x48:${OZZY}:sell`, ts: 1788637413, ts_estimated: false, tx: TX, side: "sell",
  usd: 1088.30111, amount: 46234.38718118, amount_raw: "46234387181186681453995",
  quote_amount_raw: "1088301110", quote_amount: 1088.30111, price: 0.023538780902085797,
  block: blockNumber, priced: "anchor", quote_hops: 0, token: OZZY, symbol: "OZZY", name: "Ozzy",
  symbol_resolved: true, quote_symbol: "USDG", quote_token: USDG,
  wallet: receipt.from, wallet_source: "tx-sender", venue: "v4", origin: "live-rpc",
};
const learned = metadataFromFills([wrongFill]);
assert.equal(learned.get(OZZY).decimals, 18);
assert.equal(learned.get(USDG).decimals, 6);
assert.equal(learned.get(USDG).resolved, true, "an anchor quote was a resolved, matching contract");

const directory = await mkdtemp(join(tmpdir(), "robinhood-reprice-"));
const store = new CaptureStore({ path: join(directory, "capture.sqlite"), chainId: server.EXPECTED_CHAIN_ID });
try {
  store.appendBlocks([
    { number: blockNumber, hash: receipt.blockHash, timestamp: 1788637413, source: "test", logs, fills: [wrongFill] },
    { number: blockNumber + 1, hash: "0xnext", parentHash: receipt.blockHash, timestamp: 1788637414, source: "test", logs: [], fills: [] },
  ]);
  // A row whose block was pruned by a writer that ran without foreign keys.
  store.db.exec("PRAGMA foreign_keys = OFF");
  store.db.prepare("INSERT INTO fills(chain_id, block_hash, id, block_number, timestamp, usd, canonical, payload) VALUES (?, ?, ?, ?, ?, ?, 1, ?)")
    .run(server.EXPECTED_CHAIN_ID, "0xgone", "dangling", blockNumber - 10_000, 1, 1, JSON.stringify({ id: "dangling", token: OZZY }));
  store.db.exec("PRAGMA foreign_keys = ON");
  assert.equal(store.danglingFills(), 1);
  assert.equal(store.getMetadata("decoder_version"), null, "rows predate versioning");

  const args = {
    store, decoderVersion: server.DECODER_VERSION, tradesFromLogs: server.tradesFromLogs,
    rememberMetadata: server.rememberMetadata, tokenMetadata: server.tokenMetadata,
    priceBook: server.priceBook, swapTopics: server.SWAP_TOPICS, sampler: server.sampler,
  };
  const tradesSeen = server.sampler.tradesSeen;

  const preview = await repriceCapture({ ...args, dryRun: true });
  assert.equal(preview.dry_run, true);
  assert.equal(preview.fills_before, 2, "the dangling row is counted among the rows read");
  assert.equal(preview.fills_after, 1);
  assert.equal(preview.dangling_found, 1);
  assert.equal(preview.dangling_removed, 0);
  assert.ok(preview.tokens_learned >= 2, "OZZY and USDG decimals learned from the old row");
  assert.equal(store.recentFills(10)[0].id, wrongFill.id, "a dry run writes nothing");
  assert.equal(store.getMetadata("decoder_version"), null);

  const result = await repriceCapture(args);
  assert.equal(result.skipped, false);
  assert.equal(result.blocks, 2);
  assert.equal(result.tokens_learned, 0, "nothing left to learn after the dry run");
  assert.equal(result.dangling_removed, 1);
  assert.equal(store.danglingFills(), 0);
  assert.equal(store.getMetadata("decoder_version"), server.DECODER_VERSION);
  assert.equal(server.sampler.tradesSeen, tradesSeen, "replay does not count as live ingest");

  const rows = store.canonicalFills();
  const ozzyRows = rows.filter((fill) => fill.token === OZZY);
  assert.equal(ozzyRows.length, 1, `one OZZY row after reprice, got ${ozzyRows.length}`);
  assert.ok(rows.every((fill) => fill.token !== OZZY || fill.price < 0.01), "no row keeps the mis-paired price");
  const [row] = ozzyRows;
  assert.notEqual(row.id, wrongFill.id, "the mis-paired row is gone");
  assert.equal(row.token, OZZY);
  assert.equal(row.side, "sell");
  assert.ok(Math.abs(row.price - 0.002824) < 0.00001, `repriced to ${row.price}`);
  assert.equal(row.amount_raw, "385323342248749454734459");
  assert.equal(row.wallet, receipt.from, "the transaction sender is carried over from the old row");
  assert.equal(row.wallet_source, "tx-sender");
  assert.equal(row.ts, 1788637413);
  assert.equal(row.block_hash, receipt.blockHash);
  assert.equal(row.decoder_version, server.DECODER_VERSION);
  assert.equal(store.canonicalEvents(receipt.blockHash).length, logs.length, "raw events untouched");

  assert.equal((await repriceCapture(args)).skipped, true, "same version: one-shot");
  let yields = 0;
  const again = await repriceCapture({ ...args, force: true, batchBlocks: 1, yieldBetweenBatches: async () => { yields += 1; } });
  assert.equal(yields, 2, "one yield per batch of blocks");
  assert.equal(again.fills_after, 1);
  assert.equal(store.canonicalFills().find((fill) => fill.token === OZZY).id, row.id, "forced rerun is idempotent");
  // Raw capture has metadata and sender proof even when old decoder made no fill.
  store.appendBlock({ number: blockNumber, hash: receipt.blockHash, timestamp: 1788637413,
    coverage: "full_logs", logs, fills: [], tokenMetadata: learned,
    senderByTx: [[TX, receipt.from]], poolProofs: [["pool-proof", { factory: "reviewed" }]] });
  server.tokenMetadata.clear();
  let prepared = 0;
  const recovered = await repriceCapture({ ...args, force: true, prepareBlock: async ({ block, events, evidence }) => {
    if (block.hash !== receipt.blockHash) return;
    prepared += 1;
    assert.equal(events.length, logs.length);
    assert.deepEqual(evidence.poolProofs, [["pool-proof", { factory: "reviewed" }]]);
  } });
  assert.equal(recovered.fills_after, 1, "independent captured metadata recovers previously absent fills");
  assert.equal(prepared, 1, "replay awaits per-block proof preparation");
  assert.equal(store.canonicalFills()[0].wallet, receipt.from);
  assert.equal(store.canonicalFills()[0].wallet_source, "tx-sender", "original transaction proof survives without old fill");
  const proven = { ...store.canonicalFills()[0], trust: "pinned", block_hash_verified: true, canonicality: "safe" };
  store.appendBlock({ number: blockNumber, hash: receipt.blockHash, timestamp: 1788637413,
    coverage: "full_logs", projection_complete: true, logs, fills: [proven], tokenMetadata: learned });
  await repriceCapture({ ...args, force: true });
  const replayed = store.canonicalFills()[0];
  assert.equal(replayed.trust, "pinned", "same block and fill retain original trust after replay");
  assert.equal(replayed.block_hash_verified, true);
  assert.equal(replayed.canonicality, "safe");
  const invalidate = async ({ block }) => block.hash === receipt.blockHash ? { projectionComplete: false } : undefined;
  await repriceCapture({ ...args, force: true, dryRun: true, prepareBlock: invalidate });
  assert.equal(store.blockEvidence(receipt.blockHash).projection_complete, true, "dry run cannot alter projection completeness");
  await repriceCapture({ ...args, force: true, prepareBlock: invalidate });
  assert.equal(store.blockEvidence(receipt.blockHash).projection_complete, false, "missing proof invalidates projection coverage");
} finally {
  store.close();
  await rm(directory, { recursive: true, force: true });
}
console.log("reprice: dry run, projection rebuild, dangling cleanup, version gate, idempotency passed");
