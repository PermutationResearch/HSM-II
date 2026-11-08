// A stopped collector must show up in the monitor, not hide behind an "ok"
// archive catch-up (2026-11-07: the collector died at 21:14 and the archive
// kept reporting ok with nothing new).
import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { checkSourceHeartbeat, HEARTBEAT_LIMITS } from '../research/source-heartbeat.mjs';
import { monitorOnce } from '../research/workspace-monitor.mjs';

const NOW = 1794105000;

function store(t, rows) {
  const dir = mkdtempSync(join(tmpdir(), 'heartbeat-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const path = join(dir, 'harness.sqlite');
  const db = new DatabaseSync(path);
  db.exec('CREATE TABLE observations (id INTEGER PRIMARY KEY, kind TEXT NOT NULL, key TEXT NOT NULL, observed_at REAL NOT NULL, value TEXT NOT NULL)');
  const insert = db.prepare('INSERT INTO observations(kind,key,observed_at,value) VALUES(?,?,?,?)');
  for (const [kind, age] of rows) insert.run(kind, 'NVDA', NOW - age, '{}');
  db.close();
  return { dir, path };
}

test('a collector writing every minute is ok', t => {
  const { path } = store(t, [['quote', 30], ['pool', 45], ['stock_flow_15m', 600]]);
  const report = checkSourceHeartbeat({ source: path, now: NOW });
  assert.equal(report.status, 'ok');
  assert.deepEqual(report.stale_kinds, []);
  assert.equal(report.kinds.quote.age_seconds, 30);
});

test('a collector that stopped is stale, by kind', t => {
  const { path } = store(t, [['quote', 1700], ['pool', 1760], ['stock_flow_15m', 1800]]);
  const report = checkSourceHeartbeat({ source: path, now: NOW });
  assert.equal(report.status, 'collector_stale');
  assert.deepEqual(report.stale_kinds, ['quote', 'pool']);
});

test('a kind never written is missing; no source is not configured', t => {
  const { path } = store(t, [['quote', 30]]);
  const report = checkSourceHeartbeat({ source: path, now: NOW });
  assert.equal(report.status, 'collector_stale');
  assert.equal(report.kinds.pool.status, 'missing');
  assert.equal(checkSourceHeartbeat({ source: null }).status, 'not_configured');
  assert.equal(HEARTBEAT_LIMITS.quote, 600);
});

test('quiet stock flow is reported but does not make a live collector stale', t => {
  // Seen 2026-11-07 22:01: quotes 10 s and pools 3 s old, stock flow 47 min old on a quiet Saturday night.
  const { path } = store(t, [['quote', 10], ['pool', 3], ['stock_flow_15m', 2820]]);
  const report = checkSourceHeartbeat({ source: path, now: NOW });
  assert.equal(report.status, 'ok');
  assert.equal(report.activity.stock_flow_15m.age_seconds, 2820);
});

test('the monitor records the collector heartbeat beside the archive, and a stopped collector is not ok', t => {
  const { dir, path } = store(t, [['quote', 1700], ['pool', 1700], ['stock_flow_15m', 1700]]);
  const recorded = [];
  const jobs = { recordMonitor: (product, status, report, error) => recorded.push({ product, status, report, error }), monitorStatus: () => [] };
  // Only the archive and heartbeat stages are configured; the product reviews are not.
  monitorOnce(jobs, { journal: path, archive: join(dir, 'archive.sqlite') }, NOW);
  const heartbeat = recorded.find(r => r.product === 'trenches_collector');
  assert.ok(heartbeat, recorded.map(r => r.product).join());
  assert.equal(heartbeat.status, 'collector_stale');
  assert.deepEqual(heartbeat.report.stale_kinds, ['quote', 'pool']);
});
