import assert from "node:assert/strict";
import { mkdtemp, rm } from "node:fs/promises";
import { join } from "node:path";
import { tmpdir } from "node:os";
import { CaptureStore } from "../capture-store.mjs";

const directory = await mkdtemp(join(tmpdir(), "robinhood-capture-"));
const path = join(directory, "capture.sqlite");

const log = (blockHash, txHash, logIndex) => ({
  address: "0x00000000000000000000000000000000000000aa",
  blockHash,
  transactionHash: txHash,
  logIndex,
  topics: ["0xtopic"],
  data: "0x01",
  removed: false,
});

const fill = (id, block, blockHash, usd) => ({
  id,
  block,
  block_hash: blockHash,
  ts: block,
  usd,
  token: "0x00000000000000000000000000000000000000bb",
  origin: "live-rpc",
});

try {
  const store = new CaptureStore({ path, chainId: 4663, retentionBlocks: 2 });

  const block100 = {
    number: 100,
    hash: "0xaaa",
    parentHash: "0x099",
    timestamp: 100,
    source: "log-subscription",
    logs: [log("0xaaa", "0xtx1", "0x1")],
    fills: [fill("fill-1", 100, "0xaaa", 10)],
  };

  store.appendBlock(block100);
  store.appendBlock(block100);
  assert.deepEqual(store.recentFills(10).map((row) => row.id), ["fill-1"],
    "replaying the same block must not duplicate a projected fill");
  assert.equal(store.stats().canonical_events, 1,
    "replaying the same block must not duplicate a raw event");

  store.appendBlock({
    number: 101,
    hash: "0xbbb",
    parentHash: "0xaaa",
    timestamp: 101,
    source: "log-subscription",
    logs: [log("0xbbb", "0xtx2", "0x2")],
    fills: [fill("fill-2", 101, "0xbbb", 20)],
  });
  assert.deepEqual(store.cursor(), { number: 101, hash: "0xbbb" });

  store.orphanFrom(101);
  store.appendBlock({
    number: 101,
    hash: "0xccc",
    parentHash: "0xaaa",
    timestamp: 102,
    source: "log-subscription",
    logs: [log("0xccc", "0xtx3", "0x3")],
    fills: [fill("fill-2b", 101, "0xccc", 30)],
  });
  assert.deepEqual(store.recentFills(10).map((row) => row.id), ["fill-2b", "fill-1"],
    "canonical projections must replace orphaned fills without deleting audit evidence");
  assert.equal(store.stats().orphaned_blocks, 1,
    "the replaced block must remain available as non-canonical audit evidence");

  store.appendBlock({
    number: 103,
    hash: "0xddd",
    parentHash: "0xccc",
    timestamp: 103,
    source: "log-subscription",
    logs: [log("0xddd", "0xtx4", "0x4")],
    fills: [fill("fill-3", 103, "0xddd", 40)],
  });
  assert.equal(store.stats().oldest_block, 101,
    "raw retention must evict blocks older than the configured block window");

  store.close();

  const reopened = new CaptureStore({ path, chainId: 4663, retentionBlocks: 2 });
  assert.deepEqual(reopened.recentFills(10).map((row) => row.id), ["fill-3", "fill-2b"],
    "canonical projections must survive a process restart");
  reopened.setMetadata("schema_version", "1");
  reopened.db.exec("DROP TABLE block_evidence; DROP TABLE coverage_gaps; DROP TABLE block_counts;");
  reopened.close();
  const migrated = new CaptureStore({ path, chainId: 4663 });
  assert.equal(migrated.getMetadata("schema_version"), "3", "legacy schema migrates without rewriting raw blocks");
  assert.equal(migrated.blockEvidence("0xddd").coverage, "partial", "legacy raw logs do not imply complete coverage");
  assert.equal(migrated.recentFills(5).length, 2);
  assert.equal(migrated.stats().canonical_events, 2, "migration derives compact counts from retained raw rows");
  assert.equal(migrated.stats().canonical_fills, 2);
  migrated.close();

  const historyPath = join(directory, "history.sqlite");
  const history = new CaptureStore({ path: historyPath, chainId: 4663, retentionBlocks: 0 });
  history.appendBlock({ number: 1, hash: "h1", coverage: "full_logs", tokenMetadata: [["token", { decimals: 18 }]], poolProofs: [["pool", { factory: "factory" }]], senderByTx: [["tx", "sender"]] });
  history.appendBlock({ number: 10000, hash: "h10000", coverage: "partial" });
  assert.equal(history.stats().oldest_block, 1, "zero retention preserves history");
  assert.deepEqual(history.blockEvidence("h1").senderByTx, [["tx", "sender"]]);
  assert.equal(history.canonicalTokenMetadata().get("token").decimals, 18, "metadata survives without a projected fill");
  assert.equal(history.canonicalPoolProofs().get("pool").factory, "factory");
  assert.deepEqual(history.nextMissingRange(1, 10000, { limit: 3 }), { from: 2, to: 4 });
  history.recordGap(2, 4, "RPC unavailable");
  history.appendBlock({ number: 2, hash: "h2", coverage: "full_logs" });
  history.appendBlock({ number: 2, hash: "h2", coverage: "partial" });
  assert.equal(history.blockEvidence("h2").coverage, "full_logs", "partial redelivery cannot downgrade complete evidence");
  assert.deepEqual(history.coverageGaps(1, 4), [{ from: 3, to: 4, reason: "RPC unavailable" }]);
  assert.throws(() => history.appendBlocks([{ number: 3, hash: "h3", tokenMetadata: [["bad", { decimals: 6 }]] }, { number: -1, hash: "invalid" }]));
  assert.equal(history.canonicalTokenMetadata().has("bad"), false, "metadata rolls back atomically with blocks");
  history.appendBlock({ number: 3, hash: "h3", logs: [log("h3", "partial", "1")], fills: [fill("partial", 3, "h3", 5)] });
  history.appendBlock({ number: 3, hash: "h3", coverage: "full_logs", projection_complete: true });
  history.appendBlock({ number: 3, hash: "h3", logs: [log("h3", "late", "2")], fills: [fill("late", 3, "h3", 5)] });
  assert.equal(history.canonicalEvents("h3").length, 0, "authoritative empty block replaces partial logs and rejects late partial writes");
  assert.equal(history.canonicalFills().length, 0, "authoritative projection replaces partial fills");
  assert.equal(history.stats().canonical_fills, 0, "authoritative replacement updates compact counts");
  assert.equal(history.stats().canonical_events, 0);
  assert.deepEqual(history.nextMissingRange(1, 3, { requireProjection: true }), { from: 1, to: 2 });
  assert.equal(history.stats().projection_complete_blocks, 1);
  const fullEvidence = history.blockEvidence("h1");
  history.appendBlock({ number: 1, hash: "h1", tokenMetadata: [["token", { decimals: 1 }]], poolProofs: [["pool", { factory: "forged" }]], senderByTx: [["tx", "impostor"]] });
  assert.deepEqual(history.blockEvidence("h1"), fullEvidence, "late partial same-hash evidence cannot overwrite full proofs");
  history.appendBlock({ number: 1, hash: "competing-partial", logs: [log("competing-partial", "fork", "1")] });
  assert.equal(history.canonicalBlocks().find(block => block.number === 1).hash, "h1", "partial fork cannot orphan a full canonical block");
  assert.equal(history.canonicalBlocks().some(block => block.number === 10000), true, "partial fork cannot orphan later blocks");
  assert.equal(history.setProjectionComplete("h3", false), true);
  assert.equal(history.blockEvidence("h3").projection_complete, false);
  history.orphanFrom(1);
  assert.equal(history.canonicalTokenMetadata().size, 0, "orphan proofs cannot authenticate canonical replay");
  assert.deepEqual(history.nextMissingRange(1, 2), { from: 1, to: 2 });
  history.close();
  const resumed = new CaptureStore({ path: historyPath, chainId: 4663, retentionBlocks: 0 });
  assert.deepEqual(resumed.coverageGaps(2, 4), [{ from: 2, to: 4, reason: "RPC unavailable" }], "gap evidence survives restart and reorg");
  resumed.close();

  // Regression: a live server may reuse the last stats row for statsMaxAgeMs
  // instead of walking every block on each committed write.
  const snapshotPath = join(directory, "snapshot.sqlite");
  const fresh = new CaptureStore({ path: snapshotPath, chainId: 4663, retentionBlocks: 0 });
  fresh.appendBlock({ number: 1, hash: "s1", logs: [log("s1", "stx1", "1")] });
  assert.equal(fresh.stats().canonical_events, 1);
  fresh.appendBlock({ number: 2, hash: "s2", parentHash: "s1", logs: [log("s2", "stx2", "1")] });
  assert.equal(fresh.stats().canonical_events, 2, "default statsMaxAgeMs of 0 recomputes after every write");
  fresh.close();
  let clock = 1_000_000;
  const snapshotting = new CaptureStore({ path: snapshotPath, chainId: 4663, retentionBlocks: 0, statsMaxAgeMs: 60_000, now: () => clock });
  const first = snapshotting.stats();
  assert.equal(first.canonical_events, 2);
  assert.equal(first.max_age_ms, 60_000, "stats carry their reuse window so consumers can label staleness");
  assert.equal(first.computed_at, clock);
  clock += 30_000;
  snapshotting.appendBlock({ number: 3, hash: "s3", parentHash: "s2", logs: [log("s3", "stx3", "1")] });
  assert.equal(snapshotting.stats().canonical_events, 2, "a write inside the window returns the retained snapshot");
  assert.equal(snapshotting.stats().computed_at, first.computed_at, "the snapshot keeps its original computed_at");
  clock += 30_001;
  assert.equal(snapshotting.stats().canonical_events, 3, "an expired snapshot is recomputed");
  assert.equal(snapshotting.stats().computed_at, clock);
  snapshotting.close();

  console.log("capture-store: idempotency, reorg audit trail, retention, and restart passed");
} finally {
  await rm(directory, { recursive: true, force: true });
}
