import test from 'node:test';
import assert from 'node:assert/strict';
import { DatabaseSync } from 'node:sqlite';
import { Worker } from 'node:worker_threads';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { aggregateObservation } from '../tape-observation.mjs';

const now = 2_000_000;
const fill = (id, ts, side, usd, extra = {}) => ({ id, ts, side, usd, symbol: 'MEME', origin: 'live-rpc', ...extra });

test('captured observation spans priced history beyond the visible tape and names its sample', () => {
  const rows = [fill('latest', now - 1, 'buy', 200), fill('middle', now - 180, 'sell', 50),
    fill('oldest', now - 600, 'buy', 1000), fill('unpriced', now - 360, 'buy', null)];
  const result = aggregateObservation(rows, { range: '12m', window: '1h' }, now);
  assert.equal(result.sampled, 4);
  assert.equal(result.sample_oldest, now - 600);
  assert.equal(result.observed_first, now - 600);
  assert.equal(result.observed_last, now - 1);
  assert.equal(result.last - result.first, 720);
  assert.equal(result.priced, 3);
  assert.equal(result.unpriced, 1);
  assert.equal(result.buy, 1200);
  assert.equal(result.sell, 50);
  assert.equal(result.bins.length, 24);
  assert.equal(result.sizes[0].sells, 1);
});

test('window and tape filters apply before chart totals', () => {
  const flagged = fill('flagged', now - 100, 'buy', 300, {
    flags: ['potential honeypot'], label_evidence: { 'potential honeypot': { verified: true } },
  });
  const rows = [flagged, fill('sell', now - 40, 'sell', 600), fill('old', now - 4000, 'buy', 900),
    fill('other', now - 20, 'buy', 400, { symbol: 'OTHER' })];
  const result = aggregateObservation(rows, { window: '1h', clean: true, side: 'buy', filter: 'meme' }, now);
  assert.equal(result.matched, 0);
  assert.equal(result.priced, 0);
  assert.equal(result.sampled, 4);
});

test('missing timestamps never stretch the axis back to the epoch', () => {
  const result = aggregateObservation([fill('dated', now - 10, 'buy', 5), fill('undated', null, 'sell', 20)], { range: '12m' }, now);
  assert.equal(result.sample_oldest, now - 10);
  assert.equal(result.priced, 1);
  assert.equal(result.observed_first, now - 10);
});

test('fixed clock buckets keep earlier trade volumes in the same interval as new fills arrive', () => {
  const early = fill('early', now - 65, 'buy', 25);
  const middle = fill('middle', now - 30, 'sell', 10);
  const before = aggregateObservation([early, middle], { range: '2m' }, now);
  const after = aggregateObservation([early, middle, fill('latest', now - 2, 'buy', 40)], { range: '2m' }, now);
  assert.equal(before.first, Math.floor(now / 5) * 5 + 5 - 120, 'axis starts at a clock-aligned boundary');
  assert.equal(before.last, after.last, 'a fill in the current interval cannot move the axis');
  assert.equal(before.first, after.first);
  const currentIndex = Math.floor((now - 2 - before.first) / 5);
  for (let index = 0; index < before.bins.length; index++) {
    if (index === currentIndex) continue;
    assert.deepEqual(after.bins[index], before.bins[index], `past interval ${index} stays fixed`);
  }
  assert.equal(after.buy, after.bins.reduce((sum, bin) => sum + bin.buy, 0));
  assert.equal(after.sell, after.bins.reduce((sum, bin) => sum + bin.sell, 0));
});

test('a late fill changes only the clock interval containing its chain timestamp', () => {
  const before = aggregateObservation([fill('recent', now - 5, 'buy', 12)], { range: '2m' }, now);
  const after = aggregateObservation([fill('recent', now - 5, 'buy', 12), fill('late', now - 55, 'sell', 7)], { range: '2m' }, now);
  const changed = after.bins.flatMap((bin, index) => bin.buy !== before.bins[index].buy || bin.sell !== before.bins[index].sell ? [index] : []);
  assert.deepEqual(changed, [Math.floor((now - 55 - before.first) / 5)]);
});

test('read-only worker aggregates canonical capture without returning full fills', async () => {
  const directory = mkdtempSync(join(tmpdir(), 'tape-observation-'));
  const path = join(directory, 'capture.sqlite');
  let worker;
  try {
    const db = new DatabaseSync(path);
    db.exec('CREATE TABLE fills (chain_id INTEGER, canonical INTEGER, block_number INTEGER, timestamp INTEGER, id TEXT, payload TEXT)');
    const insert = db.prepare('INSERT INTO fills VALUES (4663, ?, ?, ?, ?, ?)');
    const current = Math.floor(Date.now() / 1000);
    insert.run(1, 2, current - 10, 'current', JSON.stringify(fill('current', current - 10, 'buy', 80)));
    insert.run(0, 3, current - 5, 'orphan', JSON.stringify(fill('orphan', current - 5, 'sell', 900)));
    db.close();
    worker = new Worker(new URL('../tape-observation-worker.mjs', import.meta.url), { workerData: { path, chainId: 4663 } });
    const request = (id) => new Promise((resolve, reject) => {
      worker.once('message', resolve);
      worker.once('error', reject);
      worker.postMessage({ id, options: { window: '1h' } });
    });
    const result = await request(1);
    assert.equal(result.error, undefined);
    assert.equal(result.result.sampled, 1);
    assert.equal(result.result.buy, 80);
    assert.equal(result.result.sell, 0);
    assert.equal(JSON.stringify(result).includes('current'), false, 'API returns buckets, not full trade records');
    const revision = new DatabaseSync(path);
    revision.exec('UPDATE fills SET canonical = 0 WHERE id = \'current\'');
    revision.close();
    worker.postMessage({ invalidate: true });
    const afterReorg = await request(2);
    assert.equal(afterReorg.result.sampled, 0, 'cache invalidation removes orphaned fills before the next capture read');
  } finally {
    await worker?.terminate();
    rmSync(directory, { recursive: true, force: true });
  }
});
