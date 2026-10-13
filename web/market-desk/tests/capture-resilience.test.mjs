// Durable capture must degrade loudly and recover: a write error reports every
// lost block and a replacement worker resumes; reorg orphaning and stats run in
// the worker; retention prunes in bounded slices; a re-streamed partial block
// never overwrites verified rows it already holds.
import assert from "node:assert/strict";
import { mkdtemp, rm } from "node:fs/promises";
import { join } from "node:path";
import { tmpdir } from "node:os";
import { createCaptureWriter, estimateBlockBytes } from "../capture-writer.mjs";
import { CaptureStore } from "../capture-store.mjs";

const dir = await mkdtemp(join(tmpdir(), "capture-resilience-"));
const hash = (n, fork = 0) => "0x" + (fork ? "f" : "0") + n.toString(16).padStart(63, "0");
const block = (n, { fork = 0, coverage = "partial", fills = [] } = {}) => ({
  number: n, hash: hash(n, fork), parentHash: hash(n - 1, fork), timestamp: 1_756_000_000 + n, source: "test", coverage, projection_complete: coverage === "full_logs",
  logs: [{ address: "0x" + "aa".repeat(20), blockHash: hash(n, fork), transactionHash: hash(n * 10), logIndex: 0, topics: ["0xt"], data: "0x01" }],
  fills,
});
const writers = [];
try {
  // 1. A write failure reports the lost blocks, the worker is replaced, writes resume.
  const dropped = [];
  const writer = createCaptureWriter({ path: join(dir, "a.sqlite"), chainId: 4663, retentionBlocks: 0, flushMs: 5, restartBaseMs: 20,
    onDrop: (numbers, reason) => dropped.push({ numbers, reason }) });
  writers.push(writer);
  assert.equal(await writer.ready, true);
  writer.enqueue(block(1)); await writer.drain();
  writer.enqueue(block(2)); writer.enqueue(block(3));
  writer.simulateFailure("SQLITE_BUSY: database is locked");
  assert.deepEqual(dropped.at(-1).numbers.sort(), [2, 3], "queued and in-flight blocks are reported, not silently discarded");
  assert.match(dropped.at(-1).reason, /capture write failed: SQLITE_BUSY/);
  assert.equal(writer.enqueue(block(4)), false, "writes during the restart are refused");
  assert.match(dropped.at(-1).reason, /restarting/, "and each refusal is reported with an honest reason");
  for (let i = 0; i < 200 && !writer.stats().ready; i++) await new Promise(resolve => setTimeout(resolve, 10));
  assert.equal(writer.stats().ready, true, "a replacement worker opens after the backoff");
  assert.equal(writer.stats().restarts, 1);
  assert.equal(writer.enqueue(block(5)), true, "writes resume after the restart");
  await writer.drain();
  const reader = new CaptureStore({ path: join(dir, "a.sqlite"), chainId: 4663, retentionBlocks: 0 });
  assert.deepEqual(reader.recentBlocks(10).map(row => row.number), [5, 1]);

  // 2. Orphaning runs in the worker, after every earlier write.
  writer.enqueue(block(6)); writer.enqueue(block(7));
  await writer.orphanFrom(6);
  assert.deepEqual(reader.recentBlocks(10).map(row => row.number), [5, 1], "blocks 6 and 7 are non-canonical after the worker orphaned them");
  assert.equal(reader.stats().orphaned_blocks, 2);
  reader.close();
  await writer.close();

  // 3. Stats come from the worker, so /api/status never runs the scan on the main thread.
  const statsWriter = createCaptureWriter({ path: join(dir, "s.sqlite"), chainId: 4663, retentionBlocks: 0, statsEveryMs: 0, flushMs: 5 });
  writers.push(statsWriter);
  await statsWriter.ready;
  statsWriter.enqueue(block(10)); await statsWriter.drain();
  assert.equal(statsWriter.storeStats().canonical_blocks, 1);
  await statsWriter.close();

  // 4. Retention prunes at most pruneSliceBlocks heights per batch.
  const sliced = new CaptureStore({ path: join(dir, "p.sqlite"), chainId: 4663, retentionBlocks: 0 });
  sliced.appendBlocks(Array.from({ length: 100 }, (_, i) => block(i + 1)));
  sliced.close();
  const pruning = new CaptureStore({ path: join(dir, "p.sqlite"), chainId: 4663, retentionBlocks: 10, pruneSliceBlocks: 25 });
  pruning.appendBlocks([block(101)]);
  let stats = pruning.stats();
  assert.equal(stats.oldest_block, 26, "the first batch removes one 25-height slice, not the whole 90-block backlog");
  assert.equal(stats.prune_backlog_blocks, 91 - 26);
  for (let n = 102; stats.oldest_block < 92; n += 1) { pruning.appendBlocks([block(n)]); stats = pruning.stats(); }
  assert.ok(stats.newest_block - stats.oldest_block <= 10, "slices converge to the configured window");
  assert.equal(pruning.db.prepare("PRAGMA auto_vacuum").get().auto_vacuum, 2, "new capture files can return pruned pages");
  pruning.close();

  // 5. A verified block that was orphaned and is re-streamed as partial keeps its verified fills.
  const store = new CaptureStore({ path: join(dir, "r.sqlite"), chainId: 4663, retentionBlocks: 0 });
  store.appendBlocks([block(50, { coverage: "full_logs", fills: [{ id: "f50", block: 50, ts: 1, usd: 100, verified: true }] })]);
  store.orphanFrom(50); // a reorg announcement orphans it
  assert.equal(store.cursor(), null);
  store.appendBlocks([block(50, { coverage: "partial", fills: [{ id: "f50", block: 50, ts: 1, usd: 1, verified: false }] })]); // the same block returns through the stream, partially
  assert.equal(store.cursor().hash, hash(50), "the returning block is canonical again");
  const [fill] = store.recentFills(5);
  assert.equal(fill.verified, true, "verified payload survives");
  assert.equal(fill.usd, 100);
  assert.equal(store.blockEvidence(hash(50)).coverage, "full_logs");
  store.close();

  assert.ok(estimateBlockBytes(block(1)) > 0 && estimateBlockBytes({}) > 0);
  console.log("capture-resilience: failures report lost blocks and restart, worker-side orphan and stats, sliced retention, verified rows survive a re-stream");
} finally {
  await Promise.allSettled(writers.map(writer => writer.close()));
  await rm(dir, { recursive: true, force: true });
}
