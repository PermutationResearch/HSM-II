// Off-main-thread SQLite writer. node:sqlite is synchronous by design; run on
// the event loop it starves everything else. Measured on this codebase: after
// ~9 minutes of full-rate ingest the main thread was inside sqlite3_step for
// most samples, the process sat in uninterruptible I/O wait, and the HTTP
// server stopped accepting TCP connections while the WAL kept growing.
//
// This worker owns the write connection (SQLite WAL: one writer, many
// readers). Batches arrive by postMessage and commit in one transaction each;
// reorg orphaning and the periodic stats scan run here too, so neither blocks
// the event loop.
import { Worker, isMainThread, parentPort, workerData } from "node:worker_threads";
import { fileURLToPath } from "node:url";

if (!isMainThread) {
  const { CaptureStore } = await import("./capture-store.mjs");
  const { statsEveryMs = 15_000, ...storeOptions } = workerData;
  let store = null, statsAt = 0;
  try {
    store = new CaptureStore({ ...storeOptions, statsMaxAgeMs: statsEveryMs });
    parentPort.postMessage({ type: "ready", stats: store.stats() });
    statsAt = Date.now();
  } catch (error) {
    parentPort.postMessage({ type: "error", fatal: true, message: error.message });
  }
  // The O(stored blocks) stats scan runs here, at most once per statsEveryMs.
  const dueStats = () => {
    if (Date.now() - statsAt < statsEveryMs) return undefined;
    statsAt = Date.now();
    try { return store.stats(); } catch { return undefined; }
  };
  parentPort.on("message", (message) => {
    if (!store) return;
    if (message.type === "append") {
      const started = performance.now();
      try {
        const counts = store.appendBlocks(message.blocks);
        parentPort.postMessage({ type: "ack", seq: message.seq, ...counts, ms: performance.now() - started, stats: dueStats() });
      } catch (error) {
        parentPort.postMessage({ type: "error", seq: message.seq, message: error.message, blocks: message.blocks.length });
      }
    } else if (message.type === "orphan") {
      try { store.orphanFrom(message.from); parentPort.postMessage({ type: "orphaned", seq: message.seq, stats: dueStats() }); }
      catch (error) { parentPort.postMessage({ type: "orphaned", seq: message.seq, error: error.message }); }
    } else if (message.type === "close") {
      try { store.db.exec("PRAGMA wal_checkpoint(TRUNCATE)"); } catch { /* best effort */ }
      try { store.close(); } catch { /* closing */ }
      parentPort.postMessage({ type: "closed" });
    }
  });
}

// Estimate without serializing the block: postMessage clones it anyway, and a
// JSON.stringify per block just to size it doubled the main-thread cost.
export function estimateBlockBytes(block) {
  let bytes = 512;
  for (const log of block?.logs ?? []) bytes += 256 + String(log?.data ?? "").length + 70 * (log?.topics?.length ?? 0);
  bytes += 1_500 * (block?.fills?.length ?? 0);
  for (const key of ["tokenMetadata", "poolProofs", "senderByTx"]) {
    const value = block?.[key];
    bytes += 200 * (value instanceof Map ? value.size : Array.isArray(value) ? value.length : value ? Object.keys(value).length : 0);
  }
  return bytes;
}

// Main-thread facade: a bounded queue that flushes on whichever comes first --
// FLUSH_MS, FLUSH_RECORDS, or FLUSH_BYTES -- and refuses to grow past a cap.
// Overflow and write failures are counted, surfaced, and reported block by
// block through onDrop, never silent (the research doc's rule: "never silently
// drop while claiming coverage"). A failed worker is replaced with backoff.
export function createCaptureWriter({
  path, chainId, retentionBlocks = 6_000, pruneSliceBlocks = 2_000, statsEveryMs = 15_000,
  flushMs = 50, flushRecords = 500, flushBytes = 4 * 1024 * 1024,
  maxQueued = 20_000, maxQueuedBytes = 64 * 1024 * 1024,
  restartBaseMs = 1_000, restartMaxMs = 60_000,
  onOverload = null, onDrop = null,
} = {}) {
  const queue = [];
  const latencies = [];
  const state = {
    ready: false, closed: false, seq: 0, restarts: 0, restarting: false,
    queued: 0, queued_bytes: 0, in_flight: 0, in_flight_blocks: 0, in_flight_bytes: 0,
    batches: 0, blocks: 0, events: 0, fills: 0,
    dropped_blocks: 0, failed_blocks: 0, overload: false, errors: 0, last_error: null,
    last_commit_ms: null,
  };
  let worker = null, timer = null, restartTimer = null, activeBarrier = false, closePromise = null, workerClosed = false;
  let inFlight = [], latestStats = null, restartDelay = restartBaseMs, unreportedFailure = null;
  let termination = Promise.resolve();
  const pendingOrphans = new Map();
  let readyResolve;
  const ready = new Promise((resolve) => { readyResolve = resolve; });

  function drop(blocks, reason) {
    if (!blocks.length) return;
    try { onDrop?.(blocks.map(block => block?.number).filter(Number.isSafeInteger), reason); } catch { /* reporting must not throw into the writer */ }
  }

  function spawn() {
    workerClosed = false;
    const current = new Worker(fileURLToPath(import.meta.url), { workerData: { path, chainId, retentionBlocks, pruneSliceBlocks, statsEveryMs } });
    worker = current;
    current.on("message", (message) => {
      if (worker !== current) return;
      if (message.stats) latestStats = message.stats;
      if (message.type === "closed") { workerClosed = true; return; }
      if (message.type === "ready") {
        state.ready = true; state.restarting = false; restartDelay = restartBaseMs;
        readyResolve(true); flush(); return;
      }
      if (message.type === "ack") {
        state.in_flight = 0; state.in_flight_blocks = 0; state.in_flight_bytes = 0; inFlight = [];
        unreportedFailure = null;
        state.batches += 1; state.blocks += message.blocks; state.events += message.events; state.fills += message.fills;
        state.last_commit_ms = message.ms; latencies.push(message.ms); if (latencies.length > 500) latencies.shift();
        if (state.overload && state.queued < maxQueued / 2) state.overload = false;
        flush();
        return;
      }
      if (message.type === "orphaned") {
        const pending = pendingOrphans.get(message.seq);
        pendingOrphans.delete(message.seq);
        if (message.error) pending?.reject(new Error(message.error)); else pending?.resolve();
        return;
      }
      if (message.type === "error") fail(new Error(message.message));
    });
    current.on("error", (error) => { if (worker === current) fail(error); });
    current.on("exit", (code) => {
      if (worker !== current) return;
      state.ready = false;
      if (!workerClosed && !state.closed) fail(new Error(`writer exited with code ${code}`));
    });
  }

  // A write error loses the in-flight batch and everything queued behind it:
  // each lost block is reported, the worker is replaced after a backoff, and
  // enqueue refuses (and reports) until the replacement is ready.
  function fail(error) {
    const failure = error instanceof Error ? error : new Error(String(error));
    unreportedFailure = failure;
    state.errors += 1; state.last_error = failure.message; state.ready = false;
    const lost = [...inFlight, ...queue.filter(item => !item.action).map(item => item.block)];
    inFlight = [];
    state.failed_blocks += lost.length;
    drop(lost, `capture write failed: ${failure.message}`);
    for (const item of queue.splice(0)) item.reject?.(failure);
    for (const pending of pendingOrphans.values()) pending.reject(failure);
    pendingOrphans.clear();
    state.queued = 0; state.queued_bytes = 0; state.in_flight = 0; state.in_flight_blocks = 0; state.in_flight_bytes = 0;
    const previous = worker; worker = null;
    if (state.closed || (state.batches === 0 && state.restarts === 0 && !state.restarting)) readyResolve(false);
    state.restarting = !state.closed;
    clearTimeout(restartTimer);
    // The previous worker can still own SQLite locks after terminate() returns.
    if (previous) termination = previous.terminate();
    termination.then(() => {
      if (state.closed) return;
      restartTimer = setTimeout(() => { state.restarts += 1; spawn(); }, restartDelay);
      restartTimer.unref?.();
      restartDelay = Math.min(restartMaxMs, restartDelay * 2);
    }, error => {
      state.restarting = false;
      state.last_error = `capture worker termination failed: ${error.message}`;
    });
  }

  function flush() {
    if (timer) { clearTimeout(timer); timer = null; }
    if (!worker || !queue.length || !state.ready || state.in_flight || activeBarrier) return;
    if (queue[0].action) {
      const item = queue.shift(); activeBarrier = true;
      Promise.resolve().then(item.action).then(item.resolve, item.reject).finally(() => {
        activeBarrier = false; flush();
      });
      return;
    }
    const blocks = []; let bytes = 0;
    while (queue.length && !queue[0].action) {
      const item = queue.shift(); blocks.push(item.block); bytes += item.bytes;
    }
    state.queued -= blocks.length; state.queued_bytes -= bytes;
    state.in_flight = 1; state.in_flight_blocks = blocks.length; state.in_flight_bytes = bytes; state.seq += 1;
    inFlight = blocks;
    try { worker.postMessage({ type: "append", seq: state.seq, blocks }); } catch (error) { fail(error); }
  }

  function enqueue(block) {
    if (state.closed) return false;
    // Before the first open, blocks queue and flush on ready; during a restart after a failure they are refused and reported.
    if (state.restarting || (!worker && !state.ready)) { state.failed_blocks += 1; drop([block], "capture writer restarting after a write failure"); return false; }
    const bytes = estimateBlockBytes(block);
    if (state.queued + state.in_flight_blocks >= maxQueued || state.queued_bytes + state.in_flight_bytes + bytes > maxQueuedBytes) {
      state.dropped_blocks += 1;
      drop([block], "capture queue overflow");
      if (!state.overload) { state.overload = true; onOverload?.(state); }
      return false;
    }
    queue.push({ block, bytes }); state.queued += 1; state.queued_bytes += bytes;
    if (state.queued >= flushRecords || state.queued_bytes >= flushBytes) flush();
    else if (!timer) timer = setTimeout(flush, flushMs);
    return true;
  }

  // A FIFO marker: earlier writes commit before action, later enqueues remain
  // bounded and wait until action settles. Callers must not await this writer
  // from inside action (that would wait on its own barrier).
  function barrier(action = () => {}) {
    if (state.closed && workerClosed) return Promise.reject(new Error("capture writer is closed"));
    if (!worker || state.restarting) return Promise.reject(new Error(state.last_error ? `capture writer unavailable: ${state.last_error}` : "capture writer unavailable"));
    const promise = new Promise((resolve, reject) => { queue.push({ action, resolve, reject }); });
    flush();
    return promise;
  }
  function drain() { return barrier(); }

  // Reorg: every write queued before it commits first, then the worker marks
  // the range non-canonical on its own connection.
  function orphanFrom(from) {
    return barrier(() => new Promise((resolve, reject) => {
      if (!worker) { reject(new Error("capture writer unavailable")); return; }
      const seq = ++state.seq;
      pendingOrphans.set(seq, { resolve, reject });
      worker.postMessage({ type: "orphan", seq, from });
    }));
  }

  function stats() {
    const sorted = [...latencies].sort((a, b) => a - b);
    const pct = (p) => sorted.length ? +sorted[Math.min(sorted.length - 1, Math.floor(sorted.length * p))].toFixed(2) : null;
    return { ...state, p50_commit_ms: pct(0.5), p99_commit_ms: pct(0.99), queue_limits: { records: maxQueued, bytes: maxQueuedBytes } };
  }

  function close() {
    if (closePromise) return closePromise;
    state.closed = true;
    clearTimeout(restartTimer);
    closePromise = (async () => {
      try {
        if (worker && !state.ready && !state.restarting) await ready;
        if (!worker || !state.ready) { if (unreportedFailure) throw unreportedFailure; return; }
        await drain();
        if (unreportedFailure) throw unreportedFailure;
        const current = worker;
        await new Promise((resolve, reject) => {
          const onMessage = (message) => { if (message.type === "closed") { cleanup(); resolve(); } };
          const onExit = () => { cleanup(); reject(new Error("writer exited before close acknowledgment")); };
          const cleanup = () => { current.off("message", onMessage); current.off("exit", onExit); };
          current.on("message", onMessage); current.once("exit", onExit);
          current.postMessage({ type: "close" });
        });
      } finally {
        if (timer) clearTimeout(timer);
        await worker?.terminate();
        await termination;
      }
    })();
    return closePromise;
  }

  spawn();
  return {
    ready, enqueue, flush, drain, barrier, orphanFrom, stats, close,
    /** The latest store.stats() row computed in the worker (null until the first one arrives). */
    storeStats: () => latestStats,
    clearOverload: () => { state.overload = false; },
    // Test seam: behave exactly as if the worker had reported this write error.
    simulateFailure: (message = "simulated failure") => fail(new Error(message)),
  };
}
