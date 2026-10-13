import assert from 'node:assert/strict';
import { mkdtemp, rm } from 'node:fs/promises';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import { CaptureStore } from '../capture-store.mjs';
const directory = await mkdtemp(join(tmpdir(), 'capture-migration-performance-'));
const path = join(directory, 'history.sqlite');
let store = new CaptureStore({ path, chainId: 4663, retentionBlocks: 0 });
try {
  // Numerous small blocks and wide raw payloads reproduce historical capture
  // storage; one huge block only exercises a single primary-key range scan.
  for (let n = 0; n < 2048; n += 1) store.appendBlock({ number: n, hash: `block${n}`, coverage: 'full_logs',
    logs: Array.from({ length: 64 }, (_, i) => ({ transactionHash: `tx${i}`, logIndex: i, address: 'token', topics: ['swap'], data: 'x'.repeat(2048) })) });
  store.orphanFrom(2000);
  store.db.exec('DROP TABLE block_counts');
  store.setMetadata('schema_version', '2');
  const baselineStart = performance.now();
  const expected = store.db.prepare(`SELECT SUM((SELECT COUNT(*) FROM events e
    WHERE e.chain_id = b.chain_id AND e.block_hash = b.hash)) AS n FROM blocks b`).get().n;
  const baseline = performance.now() - baselineStart;
  store.close(); store = null;
  const migrationStart = performance.now();
  store = new CaptureStore({ path, chainId: 4663, retentionBlocks: 0 });
  const migration = performance.now() - migrationStart;
  assert.equal(expected, 2048 * 64);
  assert.equal(store.stats().canonical_events, 2000 * 64, 'migration preserves canonical counts');
  assert.equal(store.stats().orphaned_blocks, 48, 'migration preserves orphan evidence');
  console.log(`2048-block migration: ${migration.toFixed(1)} ms; legacy payload scan alone: ${baseline.toFixed(1)} ms`);
  assert.ok(migration < baseline * 0.75, `migration must avoid per-block raw payload scans (${migration.toFixed(1)} vs ${baseline.toFixed(1)} ms)`);
} finally { store?.close(); await rm(directory, { recursive: true, force: true }); }
