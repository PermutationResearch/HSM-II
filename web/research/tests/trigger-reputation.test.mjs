// Per-trigger reputation: hits graded on prices after them under the definition frozen when they fired, overlap kept
// out of the count, late live readings missed rather than graded, and watch alerts and flow ideas wired to the record.
import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createTriggerReputation, wilson, gradeMove, baseRateFrom } from '../core/trigger-reputation.mjs';
import { createWatchDesk, alertTrigger } from '../core/watch-desk.mjs';
import { createIdeaDesk } from '../core/idea-desk.mjs';
import { createJobRunner } from '../core/job-runner.mjs';

const home = t => { const d = mkdtempSync(join(tmpdir(), 'rep-')); t.after(() => rmSync(d, { recursive: true, force: true })); return d; };
const T0 = 1_794_000_000;

test('grading arithmetic: Wilson interval, a move against the trigger direction, base rate from closes', () => {
  assert.deepEqual(wilson(0, 0), null);
  const [lo, hi] = wilson(6, 10);
  assert.ok(lo > 0.3 && lo < 0.32 && hi > 0.83 && hi < 0.84, `${lo}-${hi}`);
  assert.deepEqual(gradeMove({ entry: 100, exit: 101, direction: 1, cost_bps: 10 }), { move: 0.01, hit: true });
  assert.deepEqual(gradeMove({ entry: 100, exit: 100.05, direction: 1, cost_bps: 10 }), { move: 0.0005, hit: false }, 'a move smaller than the cost is not a hit');
  assert.deepEqual(gradeMove({ entry: 100, exit: 99, direction: -1, cost_bps: 10 }), { move: 0.01, hit: true }, 'a down trigger scores a fall');
  assert.equal(gradeMove({ entry: null, exit: 99, direction: 1, cost_bps: 10 }), null);
  const closes = Array.from({ length: 41 }, (_, i) => 100 * (i % 2 ? 1.01 : 1));
  assert.deepEqual(baseRateFrom(closes, { direction: 1, cost_bps: 10 }), { rate: 0.5, windows: 40 });
  assert.equal(baseRateFrom(closes.slice(0, 10), { direction: 1, cost_bps: 10 }), null, 'too few windows is no base rate');
});

test('a Binance-referenced hit waits for its horizon, is graded on the minute closes at the hit and at the horizon, and overlaps are not counted', async t => {
  let clock = T0 * 1000;
  const asked = [], prices = { [T0]: 100, [T0 + 3600]: 101, [T0 + 600]: 100.5, [T0 + 4200]: 99, [T0 + 7200]: 102, [T0 + 10800]: 102.05 };
  const rep = createTriggerReputation({ home: home(t), now: () => clock, priceAt: async (ref, at) => { asked.push(at); return at * 1000 <= clock - 60_000 ? prices[at] ?? null : null; }, history: async () => Array.from({ length: 41 }, (_, i) => 100 * (i % 4 ? 1 : 1.01)) });
  t.after(() => rep.close());
  const def = { rule: 'test', horizon_minutes: 60, cost_bps: 10 };
  await rep.recordHit({ trigger: 'flow-v1:x:5m', source: 'screener', ref: { binance: 'BTCUSDT' }, direction: 1, horizon_minutes: 60, definition: def, at: T0 });
  const second = await rep.recordHit({ trigger: 'flow-v1:x:5m', source: 'screener', ref: { binance: 'BTCUSDT' }, direction: 1, horizon_minutes: 60, definition: def, at: T0 + 600 });
  assert.ok(second.overlaps, 'a hit inside an open hit of the same trigger and reference overlaps it');
  await rep.recordHit({ trigger: 'flow-v1:x:5m', source: 'screener', ref: { binance: 'BTCUSDT' }, direction: 1, horizon_minutes: 60, definition: def, at: T0 + 7200 });
  assert.deepEqual(await rep.gradeDue(), { graded: 0, missed: 0, waiting: 0 }, 'nothing is due before its horizon');
  clock = (T0 + 3600 + 30) * 1000;
  assert.equal((await rep.gradeDue()).waiting, 1, 'the horizon minute has not closed: wait, do not grade on an unfinished minute');
  clock = (T0 + 3600 + 120) * 1000;
  assert.deepEqual(await rep.gradeDue(), { graded: 1, missed: 0, waiting: 0 });
  assert.deepEqual(asked.slice(-2), [T0, T0 + 3600], 'entry at the hit, exit at the horizon');
  clock = (T0 + 10800 + 120) * 1000;
  await rep.gradeDue();
  const r = rep.reputation({}).triggers[0];
  assert.equal(r.trigger, 'flow-v1:x:5m');
  assert.deepEqual([r.hits, r.graded, r.hit, r.overlapping, r.pending], [3, 2, 1, 1, 0], 'the overlapping hit is kept but not graded');
  assert.equal(r.hit_rate, 0.5);
  assert.equal(r.base_rate, 0.25);
  assert.equal(r.lift, 2);
  assert.deepEqual(r.definition, def, 'the definition frozen at the hit');
});

test('a hit with no price history reads its entry live and is missed when graded too late, never graded on the wrong price', async t => {
  let clock = T0 * 1000, value = 0.42;
  const rep = createTriggerReputation({ home: home(t), now: () => clock, priceAt: async () => { throw new Error('no history for this ref'); }, live: async () => value });
  t.after(() => rep.close());
  await rep.recordHit({ trigger: 'watch:kalshi:>', source: 'watch', ref: { probe: { kind: 'kalshi', spec: { ticker: 'K' } } }, direction: 1, horizon_minutes: 60, at: T0 });
  await rep.recordHit({ trigger: 'watch:kalshi:>', source: 'watch', ref: { probe: { kind: 'kalshi', spec: { ticker: 'L' } } }, direction: 1, horizon_minutes: 60, at: T0 });
  clock = (T0 + 3600 + 600) * 1000; value = 0.5;
  assert.deepEqual(await rep.gradeDue(), { graded: 2, missed: 0, waiting: 0 }, 'within a quarter of the horizon: graded on the live reading');
  await rep.recordHit({ trigger: 'watch:kalshi:>', source: 'watch', ref: { probe: { kind: 'kalshi', spec: { ticker: 'M' } } }, direction: 1, horizon_minutes: 60, at: clock / 1000 });
  clock += (3600 + 1200) * 1000;
  assert.deepEqual(await rep.gradeDue(), { graded: 0, missed: 1, waiting: 0 }, '20 minutes late on a 60-minute horizon is beyond tolerance');
  const r = rep.reputation({}).triggers[0];
  assert.deepEqual([r.graded, r.hit, r.missed], [2, 2, 1]);
  assert.equal(r.base_rate, null, 'no history, no base rate');
});

test('a watch alert becomes a hit of its trigger: continuation for an ordinary watch, the frozen preset for a flow watch; the tick grades it', async t => {
  const dir = home(t), jobs = createJobRunner({ home: dir });
  let clock = T0 * 1000, level = 99;
  const recorded = [];
  const reputation = { recordHit: async h => { recorded.push(h); return { id: 'h' }; }, gradeDue: async () => ({ graded: 0, missed: 0, waiting: 0 }) };
  const w = createWatchDesk({ home: dir, jobs, now: () => clock, notify: () => false, reputation, refOf: x => (x.spec.asset || x.spec.symbol ? { binance: 'BTCUSDT' } : null), runTool: async () => null,
    probes: { price: async () => level, flow: async () => level > 100 ? 1 : 0 } });
  t.after(() => { w.close(); jobs.close(); });
  await w.createWatch({ name: 'BTC above 100', kind: 'price', asset: 'BTC', condition: { op: '>', value: 100 }, every_minutes: 5 });
  await w.createWatch({ name: 'BTC surge', kind: 'flow', symbol: 'BTC', interval: '5m', trigger: 'flow-v1:delta_surge_sell:5m', direction: -1, horizon_minutes: 60, cost_bps: 10, definition: { rule: 'frozen' }, condition: { op: '>', value: 0.5 }, every_minutes: 5 });
  assert.equal(recorded.length, 0, 'no alert, no hit');
  level = 101; clock += 301_000;
  const ticked = await w.tick();
  assert.deepEqual(ticked.graded, { graded: 0, missed: 0, waiting: 0 }, 'the tick grades due hits');
  assert.deepEqual(recorded.map(h => [h.trigger, h.direction, h.source, h.horizon_minutes]).sort(), [['flow-v1:delta_surge_sell:5m', -1, 'watch', 60], ['watch:price:>', 1, 'watch', 60]]);
  assert.deepEqual(recorded.find(h => h.trigger.startsWith('flow')).definition, { rule: 'frozen' });
  clock += 301_000; await w.tick();
  assert.equal(recorded.length, 2, 'edge-triggered: still true is not a new hit');
  assert.equal(alertTrigger({ kind: 'kalshi', spec: {}, condition: { op: '>', value: 1 }, every_minutes: 5 }, 2, 1, () => null), null, 'nothing to grade it on, no hit');
  assert.equal(alertTrigger({ kind: 'price', spec: {}, condition: { op: 'crosses', value: 100 }, every_minutes: 240 }, 99, 101, () => ({ binance: 'X' })).direction, -1, 'a downward cross points down');
  assert.equal(alertTrigger({ kind: 'price', spec: {}, condition: { op: 'crosses', value: 100 }, every_minutes: 240 }, 99, 101, () => ({ binance: 'X' })).horizon_minutes, 1440);
});

test('flow crossings become idea candidates carrying their trigger record; a graded trigger with lift ranks first', async t => {
  const crossings = [
    { symbol: 'AAAUSDT', interval: '5m', interval_seconds: 300, trigger: 'flow-v1:delta_surge_buy:5m', label: 'taker-buy surge', metric: 'delta_z', value: 9, direction: 1, bar_time: T0, price: 1, horizon_minutes: 60, cost_bps: 10 },
    { symbol: 'BBBUSDT', interval: '5m', interval_seconds: 300, trigger: 'flow-v1:value_area_break_up:5m', label: 'close above the value area', metric: 'close_vs_vah', value: 0.01, direction: 1, bar_time: T0, price: 2, horizon_minutes: 60, cost_bps: 10 }];
  const records = { 'flow-v1:value_area_break_up:5m': { graded: 30, hit: 18, hit_rate: 0.6, interval_95: [0.42, 0.75], base_rate: 0.4, lift: 1.5 } };
  const ideas = createIdeaDesk({ home: home(t), now: () => T0 * 1000, price: async () => 1, research: { list: () => ({ hypotheses: [] }) }, scanners: { flowCrossings: async () => crossings }, reputation: name => records[name] ?? null });
  t.after(() => ideas.close());
  const r = await ideas.tools().find(x => x.name === 'propose_ideas').handler({ focus: 'flow' });
  assert.deepEqual(r.errors, []);
  assert.deepEqual(r.ideas.map(i => i.title), ['BBBUSDT close above the value area on 5m bars', 'AAAUSDT taker-buy surge on 5m bars'], 'the trigger with a graded lift ranks above a bigger raw value');
  assert.match(r.ideas[0].thesis, /hit 18 of 30 graded times \(60\.0%, 95% 42\.0%–75\.0%\) against a 40\.0% base rate/);
  assert.match(r.ideas[1].thesis, /no graded record yet/);
  assert.deepEqual(r.ideas[1].test, { tool: 'flow_state', args: { symbol: 'AAAUSDT', interval: '5m' } });
  const none = createIdeaDesk({ home: home(t), now: () => T0 * 1000, price: async () => 1, research: { list: () => ({ hypotheses: [] }) }, scanners: {} });
  t.after(() => none.close());
  assert.deepEqual((await none.tools().find(x => x.name === 'propose_ideas').handler({ focus: 'flow' })).ideas, [], 'without a screener, no flow candidates and no error');
});
