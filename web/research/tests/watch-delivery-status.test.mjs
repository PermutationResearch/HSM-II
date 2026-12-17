import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { createWatchDesk } from '../core/watch-desk.mjs';

test('a failed notification is recorded without claiming delivery or losing the alert', async t => {
  const home = mkdtempSync(join(tmpdir(), 'watch-delivery-'));
  const desk = createWatchDesk({ home, jobs: {}, probes: { price: async () => 10 }, runTool: async () => ({}), notify: async () => { throw new Error('notification failed'); } });
  t.after(() => { desk.close(); rmSync(home, { recursive: true, force: true }); });
  await desk.createWatch({ name: 'test', kind: 'price', condition: { op: '>', value: 1 } });
  const [alert] = desk.alertHistory({}).alerts;
  assert.equal(alert.notification_status, 'failed');
  assert.equal(alert.notified, false);
});

test('a successful notification command is recorded as submitted, not verified delivery', async t => {
  const home = mkdtempSync(join(tmpdir(), 'watch-submitted-'));
  const desk = createWatchDesk({ home, jobs: {}, probes: { price: async () => 10 }, runTool: async () => ({}), notify: async () => true });
  t.after(() => { desk.close(); rmSync(home, { recursive: true, force: true }); });
  await desk.createWatch({ name: 'test', kind: 'price', condition: { op: '>', value: 1 } });
  const result = desk.alertHistory({});
  assert.equal(result.alerts[0].notification_status, 'submitted');
  assert.equal(result.alerts[0].notified, false);
  assert.match(result.note, /not verified/);
});

test('legacy alert records keep an unknown delivery status', t => {
  const home = mkdtempSync(join(tmpdir(), 'watch-legacy-'));
  const db = new DatabaseSync(join(home, 'watches.sqlite'));
  db.exec(`CREATE TABLE watches (id TEXT PRIMARY KEY, name TEXT NOT NULL, kind TEXT NOT NULL, spec TEXT NOT NULL, condition TEXT NOT NULL, every_minutes INTEGER NOT NULL, status TEXT NOT NULL, created_at INTEGER NOT NULL, last_check_at INTEGER, last_value REAL, last_state INTEGER, last_error TEXT);
    CREATE TABLE alerts (id TEXT PRIMARY KEY, watch_id TEXT NOT NULL, at INTEGER NOT NULL, value REAL, message TEXT NOT NULL, seen INTEGER NOT NULL DEFAULT 0, notified INTEGER NOT NULL DEFAULT 0);
    INSERT INTO watches VALUES ('w', 'old watch', 'price', '{}', '{}', 5, 'stopped', 1, NULL, NULL, NULL, NULL);
    INSERT INTO alerts VALUES ('a', 'w', 1, 2, 'old alert', 0, 1);`);
  db.close();
  const desk = createWatchDesk({ home, jobs: {}, probes: {}, runTool: async () => ({}) });
  t.after(() => { desk.close(); rmSync(home, { recursive: true, force: true }); });
  const [alert] = desk.alertHistory({}).alerts;
  assert.equal(alert.notification_status, 'unknown');
  assert.equal(alert.notified, false);
});
