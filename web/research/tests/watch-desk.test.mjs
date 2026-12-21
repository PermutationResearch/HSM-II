// Watches and schedules with fake probes and a fake clock: every check is kept, an alert fires when the condition
// turns true (not on every check while it stays true), a gap while the workspace was down is recorded, and only
// read-only tools can be scheduled.
import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createWatchDesk, holds } from '../core/watch-desk.mjs';
import { createJobRunner } from '../core/job-runner.mjs';

function setup(t, values) {
  const home = mkdtempSync(join(tmpdir(), 'watch-'));
  let clock = Date.UTC(2026, 10, 8, 12), i = 0;
  const notes = [], ran = [];
  const jobs = createJobRunner({ home, now: () => clock });
  const desk = createWatchDesk({ home, jobs, now: () => clock, notify: (title, message) => { notes.push([title, message]); return true; },
    probes: { price: async () => { const v = values[Math.min(i, values.length - 1)]; i += 1; if (v instanceof Error) throw v; return v; } },
    runTool: async (name, args) => { ran.push([name, args]); return { kind: 'x', ok: true }; }, readOnlyTools: () => ['get_series'] });
  t.after(() => { desk.close(); jobs.close(); rmSync(home, { recursive: true, force: true }); });
  return { desk, jobs, notes, ran, advance: minutes => { clock += minutes * 60_000; } };
}

test('conditions: above, below, crossing and a move from the first value', () => {
  assert.equal(holds({ op: '>', value: 10 }, 11), true);
  assert.equal(holds({ op: '<', value: 10 }, 11), false);
  assert.equal(holds({ op: 'crosses', value: 10 }, 11, 9), true);
  assert.equal(holds({ op: 'crosses', value: 10 }, 11, 10.5), false);
  assert.equal(holds({ op: 'moves_pct', value: 5, base: 100 }, 94), true);
  assert.equal(holds({ op: '>', value: 10 }, NaN), false);
});

test('an alert fires once when the condition turns true, again only after it was false; every check is a sample', async t => {
  const { desk, notes, advance } = setup(t, [90, 95, 101, 103, 99, 104]);
  const created = await desk.createWatch({ name: 'BTC over 100', kind: 'price', asset: 'BTC', series_kind: 'crypto', condition: { op: '>', value: 100 }, every_minutes: 5 });
  assert.equal(created.first.value, 95, 'the first read checks the source, the watch then takes its own first sample');
  for (let k = 0; k < 4; k += 1) { advance(5); await desk.tick(); }
  const status = desk.watchStatus({ id: created.watch.id });
  assert.deepEqual(status.samples.map(s => s.value), [95, 101, 103, 99, 104]);
  assert.deepEqual(notes.map(n => n[1]), ['BTC over 100: 101 (> 100)', 'BTC over 100: 104 (> 100)'], 'not at 103 while it stayed above');
  assert.equal(desk.alertHistory({}).alerts.length, 2);
  assert.equal(desk.listWatches().unseen_alerts, 0, 'reading the history marks alerts seen');
});

test('a limited alert history marks only the returned alerts seen', async t => {
  const { desk, advance } = setup(t, [90, 95, 101, 99, 104]);
  const { watch } = await desk.createWatch({ name: 'w', kind: 'price', asset: 'BTC', condition: { op: '>', value: 100 }, every_minutes: 5 });
  for (let k = 0; k < 3; k += 1) { advance(5); await desk.tick(); }
  assert.equal(desk.listWatches().unseen_alerts, 2);
  assert.deepEqual(desk.alertHistory({ limit: 1 }).alerts.map(a => a.value), [104]);
  const history = desk.alertHistory({ id: watch.id, mark_seen: false });
  assert.deepEqual(history.alerts.map(a => [a.value, a.seen]), [[104, true], [101, false]]);
  assert.equal(desk.listWatches().unseen_alerts, 1);
});

test('a source error is a sample with its error, and a gap while the workspace was down is recorded', async t => {
  const { desk, advance } = setup(t, [50, 50, new Error('Coinbase returned HTTP 503'), 51]);
  const { watch } = await desk.createWatch({ name: 'w', kind: 'price', asset: 'BTC', condition: { op: '>', value: 100 }, every_minutes: 5 });
  advance(5); await desk.tick();
  advance(65); await desk.tick();
  const s = desk.watchStatus({ id: watch.id });
  assert.equal(s.samples[1].error, 'Coinbase returned HTTP 503');
  assert.equal(s.gaps.length, 1);
  assert.equal(s.gaps[0].missed_minutes, 60);
  await desk.tick();
  assert.equal(desk.watchStatus({ id: watch.id }).samples.length, 3, 'not due again yet: no extra sample');
});

test('a watch that cannot read a first value is not saved; schedules accept only read-only tools and run as jobs', async t => {
  const { desk, jobs, ran } = setup(t, [new Error('down'), null]);
  await assert.rejects(desk.createWatch({ name: 'x', kind: 'price', asset: 'BTC', condition: { op: '>', value: 1 } }), /down/);
  await assert.rejects(desk.createWatch({ name: 'y', kind: 'price', asset: 'BTC', condition: { op: '>', value: 1 } }), /could not read a first value/, 'a source that answers with no number saves nothing either');
  assert.equal(desk.listWatches().watches.length, 0);
  await assert.rejects(desk.scheduleRun({ tool: 'create_watch', args: {} }), /only read-only research tools/);
  const s = await desk.scheduleRun({ tool: 'get_series', args: { asset: 'BTC' }, every_minutes: 60 });
  const done = await jobs.settled(s.first_job.id);
  assert.equal(done.status, 'done');
  assert.equal(done.result.tool, 'get_series');
  assert.deepEqual(ran, [['get_series', { asset: 'BTC' }]]);
});
