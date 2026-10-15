import { DatabaseSync } from "node:sqlite";
import { dirname } from "node:path";
import { mkdirSync } from "node:fs";

const SCHEMA_VERSION = 3;

function finiteInteger(value, label) {
  const number = Number(value);
  if (!Number.isSafeInteger(number) || number < 0) throw new TypeError(`${label} must be a non-negative safe integer`);
  return number;
}

function json(value) {
  return JSON.stringify(value, (_key, item) => typeof item === "bigint" ? item.toString() : item);
}

/**
 * Durable, single-writer capture log for raw EVM facts and their projections.
 *
 * Interface guarantees:
 * - appends are idempotent by block hash/log identity/fill identity;
 * - orphaned fork data is retained but excluded from canonical reads;
 * - a SQLite transaction commits the block, raw logs, and fills together;
 * - retention is an explicit block-height window, never an accidental heap cap.
 */
export class CaptureStore {
  constructor({ path, chainId, retentionBlocks = 6_000, pruneSliceBlocks = 2_000, statsMaxAgeMs = 0, now = Date.now }) {
    if (!path) throw new TypeError("capture store path is required");
    this.path = path;
    this.chainId = finiteInteger(chainId, "chainId");
    this.retentionBlocks = finiteInteger(retentionBlocks, "retentionBlocks");
    if (this.retentionBlocks) this.retentionBlocks = Math.max(2, this.retentionBlocks);
    this.lastPrunedAt = null;
    // Retention deletes at most this many heights per append batch. Turning a
    // window on over a large existing file must not become one multi-gigabyte
    // DELETE (one transaction, a WAL the size of the database, a stalled writer).
    this.pruneSliceBlocks = Math.max(1, finiteInteger(pruneSliceBlocks, "pruneSliceBlocks"));
    this.pruneBacklogBlocks = 0;
    // stats() walks blocks JOIN block_counts JOIN block_evidence synchronously
    // on the caller's thread. Measured on a 13 GB capture (130k blocks) it took
    // 16-19 s while the planner probed block_evidence by primary key and ~1 s
    // with the covering index forced. A positive statsMaxAgeMs lets a live
    // server reuse the last computed row for that long instead of recomputing
    // on every committed block; the default recomputes after every write.
    this.statsMaxAgeMs = Math.max(0, Number(statsMaxAgeMs) || 0);
    this.now = now;
    this.statsSnapshot = null;

    mkdirSync(dirname(path), { recursive: true });
    this.db = new DatabaseSync(path);
    // Takes effect only on a new, empty file: pruned pages can then be returned
    // to the filesystem with incremental_vacuum instead of only being reused.
    this.db.exec("PRAGMA auto_vacuum = INCREMENTAL");
    this.db.exec(`
      PRAGMA journal_mode = WAL;
      PRAGMA synchronous = NORMAL;
      PRAGMA foreign_keys = ON;
      PRAGMA busy_timeout = 5000;
      PRAGMA temp_store = MEMORY;

      CREATE TABLE IF NOT EXISTS metadata (
        key TEXT PRIMARY KEY,
        value TEXT NOT NULL
      );

      CREATE TABLE IF NOT EXISTS blocks (
        chain_id INTEGER NOT NULL,
        number INTEGER NOT NULL,
        hash TEXT NOT NULL,
        parent_hash TEXT,
        timestamp INTEGER,
        source TEXT NOT NULL,
        canonical INTEGER NOT NULL CHECK (canonical IN (0, 1)),
        observed_at INTEGER NOT NULL,
        PRIMARY KEY (chain_id, hash)
      ) WITHOUT ROWID;

      CREATE UNIQUE INDEX IF NOT EXISTS blocks_canonical_height
        ON blocks(chain_id, number) WHERE canonical = 1;
      CREATE INDEX IF NOT EXISTS blocks_height
        ON blocks(chain_id, number DESC);

      CREATE TABLE IF NOT EXISTS block_evidence (
        chain_id INTEGER NOT NULL, block_hash TEXT NOT NULL,
        coverage TEXT NOT NULL, projection_complete INTEGER NOT NULL DEFAULT 0,
        payload TEXT NOT NULL,
        PRIMARY KEY(chain_id, block_hash),
        FOREIGN KEY(chain_id, block_hash) REFERENCES blocks(chain_id, hash) ON DELETE CASCADE
      ) WITHOUT ROWID;
      CREATE INDEX IF NOT EXISTS block_evidence_coverage
        ON block_evidence(chain_id, block_hash, coverage, projection_complete);
      CREATE TABLE IF NOT EXISTS block_counts (
        chain_id INTEGER NOT NULL, block_hash TEXT NOT NULL,
        events INTEGER NOT NULL, fills INTEGER NOT NULL,
        PRIMARY KEY(chain_id, block_hash),
        FOREIGN KEY(chain_id, block_hash) REFERENCES blocks(chain_id, hash) ON DELETE CASCADE
      ) WITHOUT ROWID;
      CREATE TABLE IF NOT EXISTS coverage_gaps (
        chain_id INTEGER NOT NULL, from_block INTEGER NOT NULL, to_block INTEGER NOT NULL,
        reason TEXT NOT NULL,
        PRIMARY KEY(chain_id, from_block, to_block, reason)
      ) WITHOUT ROWID;

      CREATE TABLE IF NOT EXISTS events (
        chain_id INTEGER NOT NULL,
        block_hash TEXT NOT NULL,
        tx_hash TEXT NOT NULL,
        log_index TEXT NOT NULL,
        address TEXT NOT NULL,
        topic0 TEXT,
        canonical INTEGER NOT NULL CHECK (canonical IN (0, 1)),
        payload TEXT NOT NULL,
        PRIMARY KEY (chain_id, block_hash, tx_hash, log_index, address),
        FOREIGN KEY (chain_id, block_hash) REFERENCES blocks(chain_id, hash) ON DELETE CASCADE
      ) WITHOUT ROWID;

      CREATE INDEX IF NOT EXISTS events_canonical_block
        ON events(chain_id, canonical, block_hash);

      CREATE TABLE IF NOT EXISTS fills (
        chain_id INTEGER NOT NULL,
        block_hash TEXT NOT NULL,
        id TEXT NOT NULL,
        block_number INTEGER NOT NULL,
        timestamp INTEGER,
        usd REAL,
        canonical INTEGER NOT NULL CHECK (canonical IN (0, 1)),
        payload TEXT NOT NULL,
        PRIMARY KEY (chain_id, block_hash, id),
        FOREIGN KEY (chain_id, block_hash) REFERENCES blocks(chain_id, hash) ON DELETE CASCADE
      ) WITHOUT ROWID;

      CREATE INDEX IF NOT EXISTS fills_canonical_recent
        ON fills(chain_id, canonical, block_number DESC, timestamp DESC);
      CREATE INDEX IF NOT EXISTS fills_canonical_usd
        ON fills(chain_id, canonical, usd DESC);
    `);

    this.#validateMetadata();
    // Additive migration. Existing raw rows are untouched; only missing compact
    // count rows are derived. Normal opens do no raw-history scan.
    // Both canonical values are explicit so SQLite counts from the narrow
    // events_canonical_block covering index, rather than reading the wide raw
    // payload primary-key pages separately for every historical block.
    this.db.exec(`INSERT INTO block_counts(chain_id, block_hash, events, fills)
      SELECT b.chain_id, b.hash,
        (SELECT COUNT(*) FROM events e WHERE e.chain_id = b.chain_id AND e.canonical IN (0, 1) AND e.block_hash = b.hash),
        (SELECT COUNT(*) FROM fills f WHERE f.chain_id = b.chain_id AND f.block_hash = b.hash)
      FROM blocks b LEFT JOIN block_counts c ON c.chain_id = b.chain_id AND c.block_hash = b.hash
      WHERE c.block_hash IS NULL`);
    this.readCache = { version: null, stats: null, ranges: new Map() };
    this.dataVersion = this.db.prepare("PRAGMA data_version");
    this.localChanges = this.db.prepare("SELECT total_changes() AS changes");
    this.statements = {
      canonicalAtHeight: this.db.prepare(
        "SELECT hash FROM blocks WHERE chain_id = ? AND number = ? AND canonical = 1"
      ),
      orphanBlocksFrom: this.db.prepare(
        "UPDATE blocks SET canonical = 0 WHERE chain_id = ? AND number >= ? AND canonical = 1"
      ),
      orphanEventsFrom: this.db.prepare(`
        UPDATE events SET canonical = 0
        WHERE chain_id = ? AND canonical = 1 AND block_hash IN (
          SELECT hash FROM blocks WHERE chain_id = ? AND number >= ?
        )
      `),
      orphanFillsFrom: this.db.prepare(
        "UPDATE fills SET canonical = 0 WHERE chain_id = ? AND canonical = 1 AND block_number >= ?"
      ),
      upsertBlock: this.db.prepare(`
        INSERT INTO blocks(chain_id, number, hash, parent_hash, timestamp, source, canonical, observed_at)
        VALUES (?, ?, ?, ?, ?, ?, 1, ?)
        ON CONFLICT(chain_id, hash) DO UPDATE SET
          number = excluded.number,
          parent_hash = excluded.parent_hash,
          timestamp = COALESCE(excluded.timestamp, blocks.timestamp),
          source = excluded.source,
          canonical = 1,
          observed_at = excluded.observed_at
      `),
      insertEvent: this.db.prepare(`
        INSERT INTO events(chain_id, block_hash, tx_hash, log_index, address, topic0, canonical, payload)
        VALUES (?, ?, ?, ?, ?, ?, 1, ?)
        ON CONFLICT(chain_id, block_hash, tx_hash, log_index, address) DO UPDATE SET
          canonical = 1,
          payload = excluded.payload
      `),
      insertFill: this.db.prepare(`
        INSERT INTO fills(chain_id, block_hash, id, block_number, timestamp, usd, canonical, payload)
        VALUES (?, ?, ?, ?, ?, ?, 1, ?)
        ON CONFLICT(chain_id, block_hash, id) DO UPDATE SET
          canonical = 1,
          timestamp = excluded.timestamp,
          usd = excluded.usd,
          payload = excluded.payload
      `),
      deleteOldBlocks: this.db.prepare(
        "DELETE FROM blocks WHERE chain_id = ? AND number < ?"
      ),
      oldestBlock: this.db.prepare("SELECT MIN(number) AS number FROM blocks WHERE chain_id = ?"),
      recanonBlock: this.db.prepare("UPDATE blocks SET canonical = 1 WHERE chain_id = ? AND hash = ?"),
      recanonEvents: this.db.prepare("UPDATE events SET canonical = 1 WHERE chain_id = ? AND block_hash = ?"),
      recanonFills: this.db.prepare("UPDATE fills SET canonical = 1 WHERE chain_id = ? AND block_hash = ?"),
      canonicalDescending: this.db.prepare(`
        SELECT number, hash FROM blocks
        WHERE chain_id = ? AND canonical = 1 AND number <= ?
        ORDER BY number DESC LIMIT ?
      `),
      cursor: this.db.prepare(`
        SELECT number, hash FROM blocks
        WHERE chain_id = ? AND canonical = 1
        ORDER BY number DESC LIMIT 1
      `),
      recentFills: this.db.prepare(`
        SELECT payload FROM fills
        WHERE chain_id = ? AND canonical = 1
        ORDER BY block_number DESC, timestamp DESC, id DESC LIMIT ?
      `),
      recentLargeFills: this.db.prepare(`
        SELECT payload FROM fills
        WHERE chain_id = ? AND canonical = 1 AND usd >= ?
        ORDER BY block_number DESC, timestamp DESC, id DESC LIMIT ?
      `),
      recentBlocks: this.db.prepare(`
        SELECT number, hash FROM blocks
        WHERE chain_id = ? AND canonical = 1
        ORDER BY number DESC LIMIT ?
      `),
      stats: this.db.prepare(`
        SELECT
          SUM(CASE WHEN canonical = 1 THEN 1 ELSE 0 END) AS canonical_blocks,
          SUM(CASE WHEN canonical = 0 THEN 1 ELSE 0 END) AS orphaned_blocks,
          MIN(CASE WHEN canonical = 1 THEN number END) AS oldest_block,
          MAX(CASE WHEN canonical = 1 THEN number END) AS newest_block
        FROM blocks WHERE chain_id = ?
      `),
      canonicalEvents: this.db.prepare(
        "SELECT COUNT(*) AS count FROM events WHERE chain_id = ? AND canonical = 1"
      ),
      canonicalFills: this.db.prepare(
        "SELECT COUNT(*) AS count FROM fills WHERE chain_id = ? AND canonical = 1"
      ),
    };
  }

  #validateMetadata() {
    const version = this.db.prepare("SELECT value FROM metadata WHERE key = 'schema_version'").get()?.value;
    const storedChain = this.db.prepare("SELECT value FROM metadata WHERE key = 'chain_id'").get()?.value;
    if (version !== undefined && ![1, 2, SCHEMA_VERSION].includes(Number(version))) {
      throw new Error(`capture schema ${version} is not supported (expected ${SCHEMA_VERSION})`);
    }
    if (storedChain !== undefined && Number(storedChain) !== this.chainId) {
      throw new Error(`capture database belongs to chain ${storedChain}, not ${this.chainId}`);
    }
    const put = this.db.prepare("INSERT OR REPLACE INTO metadata(key, value) VALUES (?, ?)");
    put.run("schema_version", String(SCHEMA_VERSION));
    put.run("chain_id", String(this.chainId));
  }

  #transaction(action) {
    this.db.exec("BEGIN IMMEDIATE");
    try {
      const result = action();
      this.db.exec("COMMIT");
      return result;
    } catch (error) {
      try { this.db.exec("ROLLBACK"); } catch { /* preserve the original error */ }
      throw error;
    }
  }

  #orphanFrom(number) {
    this.statements.orphanEventsFrom.run(this.chainId, this.chainId, number);
    this.statements.orphanFillsFrom.run(this.chainId, number);
    this.statements.orphanBlocksFrom.run(this.chainId, number);
  }

  appendBlock(block) {
    return this.appendBlocks([block]);
  }

  // Many blocks in ONE transaction with ONE prune. Measured: appending per block
  // on the main thread put the event loop inside sqlite3_step for the majority
  // of samples and the HTTP server stopped accepting connections. Batching is
  // the write-side half of the fix; the writer worker is the other half.
  appendBlocks(blocks) {
    if (!Array.isArray(blocks) || !blocks.length) return { blocks: 0, events: 0, fills: 0 };
    const observedAt = Math.floor(Date.now() / 1_000);
    let events = 0, fills = 0, newest = 0;
    this.#transaction(() => {
      for (const block of blocks) {
        const counts = this.#appendBlockInTransaction(block, observedAt);
        events += counts.events; fills += counts.fills;
        if (counts.number > newest) newest = counts.number;
      }
      if (this.retentionBlocks) this.#pruneSlice(newest);
    });
    if (this.retentionBlocks) this.#returnFreePages();
    return { blocks: blocks.length, events, fills };
  }

  #pruneSlice(newest) {
    const head = Number(this.statements.cursor.get(this.chainId)?.number ?? newest);
    const cutoff = Math.max(0, head - this.retentionBlocks);
    const oldest = this.statements.oldestBlock.get(this.chainId)?.number;
    this.lastPrunedAt = head;
    if (oldest === null || oldest === undefined || Number(oldest) >= cutoff) { this.pruneBacklogBlocks = 0; return 0; }
    const upper = Math.min(cutoff, Number(oldest) + this.pruneSliceBlocks);
    const removed = this.statements.deleteOldBlocks.run(this.chainId, upper).changes;
    this.pruneBacklogBlocks = Math.max(0, cutoff - upper);
    return removed;
  }

  // Bounded: at most 1,024 pages (4 MiB at the default page size) per batch.
  #returnFreePages() {
    try {
      if (this.db.prepare("PRAGMA auto_vacuum").get()?.auto_vacuum !== 2) return;
      if ((this.db.prepare("PRAGMA freelist_count").get()?.freelist_count ?? 0) > 4_096) this.db.exec("PRAGMA incremental_vacuum(1024)");
    } catch { /* space reuse still works without returning pages */ }
  }

  /** Stored canonical blocks at or below a height, newest first (fork-point search). */
  canonicalBlocksAtOrBelow(number, limit = 32) {
    number = finiteInteger(number, "height");
    const safeLimit = Math.max(1, Math.min(1_000, finiteInteger(limit, "block limit")));
    return this.statements.canonicalDescending.all(this.chainId, number, safeLimit).map(row => ({ number: Number(row.number), hash: row.hash }));
  }

  #appendBlockInTransaction({ number, hash, parentHash = null, timestamp = null, source = "unknown", logs = [], fills = [], coverage = "partial", projection_complete = false, tokenMetadata = [], poolProofs = [], senderByTx = [] }, observedAt) {
    number = finiteInteger(number, "block number");
    if (typeof hash !== "string" || !hash) throw new TypeError("block hash is required");
    {
      if (!["full_logs", "partial"].includes(coverage)) throw new TypeError("invalid block coverage");
      const current = this.statements.canonicalAtHeight.get(this.chainId, number);
      if (coverage === "partial" && current && this.blockEvidence(current.hash).coverage === "full_logs") {
        return { number, events: 0, fills: 0 };
      }
      // A block that was orphaned and comes back (re-streamed) already holds
      // verified full-log rows: restore them as canonical rather than letting a
      // provisional partial payload overwrite verified fills.
      if (coverage === "partial" && (!current || current.hash !== hash) && this.blockEvidence(hash).coverage === "full_logs") {
        if (current) this.#orphanFrom(number);
        this.statements.recanonBlock.run(this.chainId, hash);
        this.statements.recanonEvents.run(this.chainId, hash);
        this.statements.recanonFills.run(this.chainId, hash);
        return { number, events: 0, fills: 0 };
      }
      if (current && current.hash !== hash) this.#orphanFrom(number);
      this.statements.upsertBlock.run(
        this.chainId, number, hash, parentHash, timestamp, String(source), observedAt
      );

      const previous = this.blockEvidence(hash);
      const entries = (value) => value instanceof Map ? [...value] : Array.isArray(value) ? value : Object.entries(value ?? {});
      const merge = (key, value) => [...new Map([...(previous[key] ?? []), ...entries(value)])];
      const evidence = { tokenMetadata: merge("tokenMetadata", tokenMetadata), poolProofs: merge("poolProofs", poolProofs), senderByTx: merge("senderByTx", senderByTx) };
      this.db.prepare(`INSERT INTO block_evidence(chain_id, block_hash, coverage, projection_complete, payload)
        VALUES (?, ?, ?, ?, ?) ON CONFLICT(chain_id, block_hash) DO UPDATE SET
        coverage = excluded.coverage, projection_complete = excluded.projection_complete, payload = excluded.payload`)
        .run(this.chainId, hash, previous.coverage === "full_logs" ? "full_logs" : coverage,
          Number(Boolean(coverage === "full_logs" ? projection_complete : previous.projection_complete)), json(evidence));
      if (coverage === "full_logs") {
        this.db.prepare("DELETE FROM events WHERE chain_id = ? AND block_hash = ?").run(this.chainId, hash);
        this.db.prepare("DELETE FROM fills WHERE chain_id = ? AND block_hash = ?").run(this.chainId, hash);
      }

      for (const event of logs) {
        const txHash = event.transactionHash || "unknown";
        const logIndex = String(event.logIndex ?? "unknown");
        const address = String(event.address || "unknown").toLowerCase();
        this.statements.insertEvent.run(
          this.chainId,
          hash,
          txHash,
          logIndex,
          address,
          event.topics?.[0] ?? null,
          json(event),
        );
      }

      let fillCount = 0;
      for (const projected of fills) {
        if (!projected?.id) continue;
        const payload = { ...projected, block_hash: projected.block_hash || hash };
        this.statements.insertFill.run(
          this.chainId,
          hash,
          String(projected.id),
          number,
          Number.isFinite(Number(projected.ts)) ? Number(projected.ts) : null,
          Number.isFinite(Number(projected.usd)) ? Number(projected.usd) : null,
          json(payload),
        );
        fillCount += 1;
      }
      this.#refreshBlockCounts(hash);
      return { number, events: logs.length, fills: fillCount };
    }
  }

  orphanFrom(number) {
    number = finiteInteger(number, "orphan height");
    this.#transaction(() => this.#orphanFrom(number));
  }

  cursor() {
    const row = this.statements.cursor.get(this.chainId);
    return row ? { number: Number(row.number), hash: row.hash } : null;
  }

  recentFills(limit) {
    const safeLimit = Math.max(0, Math.min(100_000, finiteInteger(limit, "fill limit")));
    return this.statements.recentFills.all(this.chainId, safeLimit).map((row) => JSON.parse(row.payload));
  }

  recentLargeFills(minUsd, limit) {
    const safeLimit = Math.max(0, Math.min(100_000, finiteInteger(limit, "fill limit")));
    return this.statements.recentLargeFills.all(this.chainId, Number(minUsd), safeLimit)
      .map((row) => JSON.parse(row.payload));
  }

  recentBlocks(limit) {
    const safeLimit = Math.max(0, Math.min(100_000, finiteInteger(limit, "block limit")));
    return this.statements.recentBlocks.all(this.chainId, safeLimit)
      .map((row) => ({ number: Number(row.number), hash: row.hash }));
  }

  #refreshBlockCounts(hash) {
    this.db.prepare(`INSERT INTO block_counts(chain_id, block_hash, events, fills)
      VALUES (?, ?, (SELECT COUNT(*) FROM events WHERE chain_id = ? AND canonical IN (0, 1) AND block_hash = ?),
        (SELECT COUNT(*) FROM fills WHERE chain_id = ? AND block_hash = ?))
      ON CONFLICT(chain_id, block_hash) DO UPDATE SET events = excluded.events, fills = excluded.fills`)
      .run(this.chainId, hash, this.chainId, hash, this.chainId, hash);
  }

  #currentReadCache() {
    // data_version changes for other SQLite connections; total_changes covers
    // this connection, including direct maintenance through the exposed db.
    const version = `${this.dataVersion.get().data_version}:${this.localChanges.get().changes}`;
    if (this.readCache.version !== version) this.readCache = { version, stats: null, ranges: new Map() };
    return this.readCache;
  }

  stats() {
    const cache = this.#currentReadCache();
    if (cache.stats) return { ...cache.stats };
    const computedAt = this.now();
    if (this.statsSnapshot && computedAt - this.statsSnapshot.computed_at < this.statsMaxAgeMs) return { ...this.statsSnapshot };
    const row = this.db.prepare(`SELECT
      COUNT(CASE WHEN b.canonical = 1 THEN 1 END) AS canonical_blocks,
      COUNT(CASE WHEN b.canonical = 0 THEN 1 END) AS orphaned_blocks,
      COALESCE(SUM(CASE WHEN b.canonical = 1 THEN c.events ELSE 0 END), 0) AS canonical_events,
      COALESCE(SUM(CASE WHEN b.canonical = 1 THEN c.fills ELSE 0 END), 0) AS canonical_fills,
      COUNT(CASE WHEN b.canonical = 1 AND e.coverage = 'full_logs' THEN 1 END) AS full_logs_blocks,
      COUNT(CASE WHEN b.canonical = 1 AND e.projection_complete = 1 THEN 1 END) AS projection_complete_blocks,
      MIN(CASE WHEN b.canonical = 1 THEN b.number END) AS oldest_block,
      MAX(CASE WHEN b.canonical = 1 THEN b.number END) AS newest_block
      FROM blocks b LEFT JOIN block_counts c ON c.chain_id = b.chain_id AND c.block_hash = b.hash
      LEFT JOIN block_evidence e INDEXED BY block_evidence_coverage ON e.chain_id = b.chain_id AND e.block_hash = b.hash
      WHERE b.chain_id = ?`).get(this.chainId);
    cache.stats = { ...row, backend: "sqlite-wal", schema_version: SCHEMA_VERSION, retention_blocks: this.retentionBlocks, prune_backlog_blocks: this.pruneBacklogBlocks, computed_at: computedAt, max_age_ms: this.statsMaxAgeMs };
    this.statsSnapshot = cache.stats;
    return { ...cache.stats };
  }

  // Missing legacy evidence is partial, even when a height has stored logs.
  blockEvidence(hash) {
    const row = this.db.prepare("SELECT coverage, projection_complete, payload FROM block_evidence WHERE chain_id = ? AND block_hash = ?").get(this.chainId, hash);
    return row ? { ...JSON.parse(row.payload), coverage: row.coverage, projection_complete: Boolean(row.projection_complete) }
      : { coverage: "partial", projection_complete: false, tokenMetadata: [], poolProofs: [], senderByTx: [] };
  }

  setProjectionComplete(hash, complete) {
    if (typeof complete !== "boolean") throw new TypeError("projection completeness must be boolean");
    return this.db.prepare(`UPDATE block_evidence SET projection_complete = ?
      WHERE chain_id = ? AND block_hash = ? AND coverage = 'full_logs'`)
      .run(Number(complete), this.chainId, String(hash)).changes > 0;
  }

  #canonicalEvidence(key) {
    const result = new Map();
    for (const row of this.db.prepare(`SELECT e.payload FROM block_evidence e JOIN blocks b
      ON b.chain_id = e.chain_id AND b.hash = e.block_hash
      WHERE b.chain_id = ? AND b.canonical = 1 ORDER BY b.number`).iterate(this.chainId)) {
      for (const [id, value] of JSON.parse(row.payload)[key] ?? []) result.set(id, value);
    }
    return result;
  }

  canonicalTokenMetadata() { return this.#canonicalEvidence("tokenMetadata"); }
  canonicalPoolProofs() { return this.#canonicalEvidence("poolProofs"); }

  // Boot-time restore of both evidence maps in ONE pass, in bounded batches
  // that yield between them, so a large capture never holds the event loop
  // for the whole scan (the synchronous version above parses every payload
  // of every canonical block back to back, once per key).
  async canonicalEvidenceChunked({ batch = 2_000, yieldBetween = () => new Promise(resolve => setImmediate(resolve)) } = {}) {
    const tokenMetadata = new Map(), poolProofs = new Map();
    const page = this.db.prepare(`SELECT b.number, e.payload FROM block_evidence e JOIN blocks b
      ON b.chain_id = e.chain_id AND b.hash = e.block_hash
      WHERE b.chain_id = ? AND b.canonical = 1 AND b.number > ? ORDER BY b.number LIMIT ?`);
    let after = -1;
    for (;;) {
      const rows = page.all(this.chainId, after, batch);
      for (const row of rows) {
        const payload = JSON.parse(row.payload);
        for (const [id, value] of payload.tokenMetadata ?? []) tokenMetadata.set(id, value);
        for (const [id, value] of payload.poolProofs ?? []) poolProofs.set(id, value);
        after = Number(row.number);
      }
      if (rows.length < batch) break;
      await yieldBetween();
    }
    return { tokenMetadata, poolProofs };
  }

  // Scans indexed stored heights, not every missing height; empty full blocks
  // are evidence too. A caller can persist its configured range in metadata.
  nextMissingRange(from, to, { limit = 200, requireProjection = false } = {}) {
    from = finiteInteger(from, "range start"); to = finiteInteger(to, "range end");
    limit = finiteInteger(limit, "range limit");
    if (!limit) throw new RangeError("range limit must be positive");
    if (from > to) return null;
    const cache = this.#currentReadCache();
    const key = `${from}:${to}:${limit}:${requireProjection}`;
    if (cache.ranges.has(key)) { const hit = cache.ranges.get(key); return hit ? { ...hit } : null; }
    const remember = (value) => {
      if (cache.ranges.size >= 32) cache.ranges.delete(cache.ranges.keys().next().value);
      cache.ranges.set(key, value); return value ? { ...value } : null;
    };
    let next = from;
    const rows = this.db.prepare(`SELECT b.number FROM blocks b JOIN block_evidence e
      ON e.chain_id = b.chain_id AND e.block_hash = b.hash
      WHERE b.chain_id = ? AND b.canonical = 1 AND b.number BETWEEN ? AND ?
        AND e.coverage = 'full_logs' ${requireProjection ? "AND e.projection_complete = 1" : ""}
      ORDER BY b.number`).iterate(this.chainId, from, to);
    for (const row of rows) {
      if (row.number > next) return remember({ from: next, to: Math.min(to, row.number - 1, next + limit - 1) });
      next = row.number + 1;
    }
    return remember(next <= to ? { from: next, to: Math.min(to, next + limit - 1) } : null);
  }

  recordGap(from, to, reason) {
    from = finiteInteger(from, "gap start"); to = finiteInteger(to, "gap end");
    if (to < from) throw new RangeError("gap end precedes start");
    this.db.prepare("INSERT OR IGNORE INTO coverage_gaps VALUES (?, ?, ?, ?)").run(this.chainId, from, to, String(reason));
  }

  coverageGaps(from = 0, to = Number.MAX_SAFE_INTEGER) {
    const result = [];
    for (const row of this.db.prepare(`SELECT from_block, to_block, reason FROM coverage_gaps
      WHERE chain_id = ? AND to_block >= ? AND from_block <= ? ORDER BY from_block, to_block, reason`).all(this.chainId, from, to)) {
      let start = Math.max(from, row.from_block); const end = Math.min(to, row.to_block);
      while (start <= end) {
        const gap = this.nextMissingRange(start, end, { limit: Number.MAX_SAFE_INTEGER });
        if (!gap) break;
        result.push({ ...gap, reason: row.reason }); start = gap.to + 1;
      }
    }
    return result;
  }

  // --- projection rebuild ------------------------------------------------------
  // Fills are a projection of the raw events. When the decoder changes, the
  // projection is rebuilt block by block from those events (see reprice.mjs);
  // the raw tables are never rewritten.

  getMetadata(key) {
    return this.db.prepare("SELECT value FROM metadata WHERE key = ?").get(String(key))?.value ?? null;
  }

  setMetadata(key, value) {
    this.db.prepare("INSERT OR REPLACE INTO metadata(key, value) VALUES (?, ?)").run(String(key), String(value));
  }

  canonicalBlocks() {
    return this.db.prepare(
      "SELECT number, hash, timestamp FROM blocks WHERE chain_id = ? AND canonical = 1 ORDER BY number ASC"
    ).all(this.chainId).map((row) => ({
      number: Number(row.number),
      hash: row.hash,
      timestamp: row.timestamp === null || row.timestamp === undefined ? null : Number(row.timestamp),
    }));
  }

  canonicalEvents(blockHash) {
    return this.db.prepare(
      "SELECT payload FROM events WHERE chain_id = ? AND canonical = 1 AND block_hash = ? ORDER BY tx_hash, log_index"
    ).all(this.chainId, String(blockHash)).map((row) => JSON.parse(row.payload));
  }

  // Every canonical fill payload, in no particular order. Measured on a 1.5 GB
  // capture: this scan is bound by reading the payload pages (180 MB for 40k
  // rows); a join or an ORDER BY on top added a third again.
  canonicalFills() {
    return this.db.prepare("SELECT payload FROM fills WHERE chain_id = ? AND canonical = 1")
      .all(this.chainId).map((row) => JSON.parse(row.payload));
  }

  // Replaces the fills of each listed block in ONE transaction. Fill ids
  // change across decoder versions, so the old rows are deleted rather than
  // upserted; events and blocks are untouched.
  replaceFills(entries) {
    if (!Array.isArray(entries) || !entries.length) return { blocks: 0, fills: 0 };
    const remove = this.db.prepare("DELETE FROM fills WHERE chain_id = ? AND block_hash = ?");
    let fills = 0;
    this.#transaction(() => {
      for (const { hash, number, fills: projected = [], projectionComplete } of entries) {
        const height = finiteInteger(number, "block number");
        if (typeof hash !== "string" || !hash) throw new TypeError("block hash is required");
        remove.run(this.chainId, hash);
        if (typeof projectionComplete === "boolean") this.setProjectionComplete(hash, projectionComplete);
        for (const fill of projected) {
          if (!fill?.id) continue;
          const payload = { ...fill, block_hash: fill.block_hash || hash };
          this.statements.insertFill.run(
            this.chainId,
            hash,
            String(fill.id),
            height,
            Number.isFinite(Number(fill.ts)) ? Number(fill.ts) : null,
            Number.isFinite(Number(fill.usd)) ? Number(fill.usd) : null,
            json(payload),
          );
          fills += 1;
        }
        this.#refreshBlockCounts(hash);
      }
    });
    return { blocks: entries.length, fills };
  }

  // Fills whose block row is gone are outside the retention contract (they
  // survive only when a writer ran without foreign keys). Counted, and removed
  // on request.
  danglingFills({ remove = false } = {}) {
    // No table alias: SQLite's DELETE does not accept one.
    const where = `
      FROM fills WHERE fills.chain_id = ?
      AND NOT EXISTS (SELECT 1 FROM blocks b WHERE b.chain_id = fills.chain_id AND b.hash = fills.block_hash)`;
    const count = Number(this.db.prepare(`SELECT COUNT(*) AS count ${where}`).get(this.chainId)?.count || 0);
    if (remove && count) this.#transaction(() => this.db.prepare(`DELETE ${where}`).run(this.chainId));
    return count;
  }

  close() {
    this.db.close();
  }
}
