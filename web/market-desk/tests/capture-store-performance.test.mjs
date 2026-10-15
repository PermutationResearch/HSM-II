import assert from 'node:assert/strict';
import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { CaptureStore } from '../capture-store.mjs';
const dir = await mkdtemp(join(tmpdir(), 'capture-stats-performance-'));
const path = join(dir, 'capture.sqlite');
const store = new CaptureStore({ path, chainId: 4663, retentionBlocks: 0 });
let reader;
try {
  for (let block = 0; block < 100; block += 1) {
    store.appendBlock({ number: block, hash: `h${block}`, coverage: 'full_logs', projection_complete: true,
      logs: Array.from({ length: 5000 }, (_, i) => ({ transactionHash: `tx${i}`, logIndex: i, address: 'token', topics: ['transfer'], data: '0x01' })) });
  }
  reader = new CaptureStore({ path, chainId: 4663, retentionBlocks: 0 });
  assert.equal(reader.stats().canonical_events, 500000);
  const started = performance.now();
  for (let i = 0; i < 25; i += 1) {
    assert.equal(reader.stats().canonical_events, 500000);
    assert.equal(reader.nextMissingRange(0, 99), null);
  }
  const elapsed = performance.now() - started;
  console.log(`25 exact stats/range reads over 500,000 events: ${elapsed.toFixed(1)} ms`);
  assert.ok(elapsed < 100, `repeated status reads must not rescan raw history: ${elapsed.toFixed(1)} ms`);
  const uncachedStart = performance.now();
  for (let i = 0; i < 25; i += 1) {
    store.setMetadata('status-test-commit', String(i));
    assert.equal(reader.stats().canonical_events, 500000);
  }
  const uncachedElapsed = performance.now() - uncachedStart;
  console.log(`25 stats reads invalidated by external commits: ${uncachedElapsed.toFixed(1)} ms`);
  assert.ok(uncachedElapsed < 100, `uncached stats must aggregate compact counts: ${uncachedElapsed.toFixed(1)} ms`);
  store.orphanFrom(99);
  assert.equal(reader.stats().canonical_events, 495000, 'external reorg invalidates cached counts');
  assert.deepEqual(reader.nextMissingRange(0, 99), { from: 99, to: 99 }, 'external reorg invalidates cached coverage');
} finally {
  reader?.close(); store.close(); await rm(dir, { recursive: true, force: true });
}
