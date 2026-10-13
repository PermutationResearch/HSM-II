import assert from "node:assert/strict";
import { mkdtemp, rm } from "node:fs/promises";
import { join } from "node:path";
import { tmpdir } from "node:os";
import { monitorEventLoopDelay } from "node:perf_hooks";
import { createCaptureWriter } from "../capture-writer.mjs";
import { CaptureStore } from "../capture-store.mjs";

const dir = await mkdtemp(join(tmpdir(), "capture-writer-"));
const path = join(dir, "capture.sqlite");
const hash = (n) => "0x" + n.toString(16).padStart(64, "0");
// Default suite exercises persistence behavior with a small footprint. Opt in
// to the original sustained load with CAPTURE_WRITER_STRESS=1.
const stress = process.env.CAPTURE_WRITER_STRESS === "1";
const blockCount = stress ? 600 : 120;
const logsPerBlock = stress ? 48 : 16;
const payloadBytes = stress ? 500 : 128;
const block = (n, logs = logsPerBlock) => ({
  number: n, hash: hash(n), parentHash: hash(n - 1), timestamp: 1_756_000_000 + n, source: "test",
  logs: Array.from({ length: logs }, (_, i) => ({ address: "0x" + "aa".repeat(20), blockHash: hash(n), transactionHash: hash(n * 1000 + (i % 6)), logIndex: i, topics: ["0xt"], data: "0x" + "ff".repeat(32), payloadPad: "x".repeat(payloadBytes) })),
  fills: [{ id: `${n}:f`, block: n, block_hash: hash(n), ts: 1_756_000_000 + n, usd: n, token: "0xbb" }],
});

const writers = [], readers = [];
let loop;
const openWriter = (options) => { const writer = createCaptureWriter(options); writers.push(writer); return writer; };
const openReader = (options) => { const reader = new CaptureStore(options); readers.push(reader); return reader; };
try {
  const writer = openWriter({ path, chainId: 4663, retentionBlocks: 6000, flushMs: 20, flushRecords: stress ? 500 : 25 });
  assert.equal(await writer.ready, true, "worker must open its own connection");

  // Default verifies batching; stress mode additionally exercises sustained load.
  loop = monitorEventLoopDelay({ resolution: 5 }); loop.enable();
  const t0 = performance.now();
  for (let n = 1; n <= blockCount; n += 1) assert.equal(writer.enqueue(block(n)), true);
  writer.flush();
  await writer.drain();
  const wall = performance.now() - t0;
  loop.disable();
  const p99 = loop.percentile(99) / 1e6, max = loop.max / 1e6;
  const s = writer.stats();
  assert.equal(s.blocks, blockCount); assert.equal(s.events, blockCount * logsPerBlock); assert.equal(s.fills, blockCount);
  assert.ok(s.batches >= 2 && s.batches <= blockCount, `expected batching, got ${s.batches} batches`);
  // In stress mode, writes stay off-thread while ~29k rows commit. A synchronous appendBlock loop of the same load measured
  // >1s stalls; assert a firm bound.
  assert.ok(max < 250, `main-thread event loop stalled ${max.toFixed(1)}ms (p99 ${p99.toFixed(1)}ms) while the worker committed ${s.events} rows in ${wall.toFixed(0)}ms`);
  console.log(`  ${blockCount} blocks / ${s.events} events committed off-thread in ${wall.toFixed(0)}ms across ${s.batches} batches; main loop p99 ${p99.toFixed(1)}ms max ${max.toFixed(1)}ms; commit p99 ${s.p99_commit_ms}ms`);

  // --- idempotency across batches: re-send the same blocks; row counts must not change ---
  for (let n = 1; n <= 100; n += 1) writer.enqueue(block(n));
  writer.flush();
  await writer.drain();
  const reader = openReader({ path, chainId: 4663 });
  const st = reader.stats();
  assert.equal(st.canonical_blocks, blockCount, "duplicate delivery must not add blocks");
  assert.equal(st.canonical_events, blockCount * logsPerBlock, "duplicate delivery must not add events");
  assert.equal(st.canonical_fills, blockCount, "duplicate delivery must not add fills");
  assert.deepEqual(reader.cursor(), { number: blockCount, hash: hash(blockCount) }, "cursor advanced in the same transaction as the data");

  // --- reorg from the main thread's own connection while the worker owns writes ---
  reader.orphanFrom(blockCount - 10);
  assert.equal(reader.stats().canonical_blocks, blockCount - 11);
  assert.equal(reader.stats().orphaned_blocks, 11, "orphaned data is retained, not deleted");

  // --- bounded queue: overflow is counted and flagged, never silent ---
  let overloadCalls = 0;
  const tiny = openWriter({ path: join(dir, "tiny.sqlite"), chainId: 4663, maxQueued: 5, flushMs: 10_000, onOverload: () => { overloadCalls += 1; } });
  await tiny.ready;
  for (let n = 1; n <= 8; n += 1) tiny.enqueue(block(n, 1));
  const ts = tiny.stats();
  assert.equal(ts.queued, 5); assert.equal(ts.dropped_blocks, 3); assert.equal(ts.overload, true); assert.equal(overloadCalls, 1);
  await tiny.close();

  // A flushed batch still consumes the global bound until acknowledged.
  const bounded = openWriter({ path: join(dir, "bounded.sqlite"), chainId: 4663, maxQueued: 2, flushRecords: 1 });
  await bounded.ready;
  assert.equal(bounded.enqueue(block(1, 0)), true);
  assert.equal(bounded.enqueue(block(2, 0)), true);
  assert.equal(bounded.enqueue(block(3, 0)), false, "in-flight writes count toward memory caps");
  await bounded.drain();
  const boundedReader = openReader({ path: join(dir, "bounded.sqlite"), chainId: 4663 });
  let releaseBarrier;
  const hold = new Promise((resolve) => { releaseBarrier = resolve; });
  const barrier = bounded.barrier(async () => {
    assert.equal(boundedReader.stats().canonical_blocks, 2, "barrier sees every earlier accepted commit");
    await hold;
    boundedReader.orphanFrom(2);
  });
  assert.equal(bounded.enqueue(block(4, 0)), true, "writes after a barrier wait without being lost");
  releaseBarrier();
  await barrier;
  await bounded.drain();
  assert.deepEqual(boundedReader.recentBlocks(5).map((row) => row.number), [4, 1], "post-barrier append cannot race reorg");
  await bounded.close();
  boundedReader.close();

  const failing = openWriter({ path: join(dir, "failure.sqlite"), chainId: 4663 });
  assert.equal(failing.enqueue({ number: -1, hash: "invalid" }), true);
  await assert.rejects(failing.drain(), /block number/, "drain reports durable write failures");
  await assert.rejects(failing.close(), /block number/, "close does not claim failed writes committed");

  await writer.close();
  reader.close();
} finally {
  loop?.disable();
  // A failed assertion or ENOSPC must not abandon worker-owned SQLite files.
  await Promise.allSettled(writers.map(writer => writer.close()));
  for (const reader of readers) { try { reader.close(); } catch { /* already closed */ } }
  await rm(dir, { recursive: true, force: true });
}
console.log("capture-writer: off-thread commits keep the main loop free, batches are idempotent, cursor is transactional, overflow is loud");
