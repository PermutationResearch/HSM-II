// The always-on flow screener: one run per closed bar after it settles, only that bar's crossings kept, each a hit of
// its trigger under the frozen definition at the bar's close; recent crossings carry their record; flow_watch and the
// idea scanner reach the desk through its extensions.
import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync, statSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createFlowScreener } from '../research/flow-screener.mjs';
import { triggerDefinition } from '../research/pinechart-flow.mjs';
import { createDeskExtensions } from '../../research/core/desk-extensions.mjs';

const BAR = 1_794_000_000; // a 5-minute boundary
const home = t => { const d = mkdtempSync(join(tmpdir(), 'flows-')); t.after(() => rmSync(d, { recursive: true, force: true })); return d; };
const crossing = (symbol, name, bar_time, direction = 1) => ({ symbol, interval: '5m', interval_seconds: 300, trigger: `flow-v1:${name}:5m`, name, label: name, metric: 'delta_z', value: 4.2 * direction, direction, bar_time, price: 2, metrics: { close: 2 }, horizon_minutes: 60, cost_bps: 10 });

function setup(t, { crossings }) {
  const dir = home(t);
  let clock = (BAR + 300 + 3) * 1000, screens = 0, fires = 0;
  const flow = { screen: async ({ symbols }) => { screens++; return { screened: symbols.length, ok: symbols.length, failed: [], engine: 'e'.repeat(64), crossings: crossings() }; }, watchValue: async () => fires };
  const binance = { universe: async ({ limit }) => [{ symbol: 'AAAUSDT' }, { symbol: 'BBBUSDT' }].slice(0, limit), priceAt: async () => null, klines: async () => ({ rows: [] }) };
  const screener = createFlowScreener({ home: dir, flow, binance, now: () => clock, settleMs: 8000 });
  const desk = createDeskExtensions({ home: dir, now: () => clock, extensions: screener.deskExtensions() });
  screener.useReputation(desk.reputation);
  t.after(() => { screener.close(); desk.close(); });
  return { dir, screener, desk, set: ms => { clock = ms; }, get screens() { return screens; }, fire: v => { fires = v; } };
}

test('one run per closed bar, after it settles; only crossings on that bar are kept and each is a frozen trigger hit at the bar close', async t => {
  const s = setup(t, { crossings: () => [crossing('AAAUSDT', 'delta_surge_buy', BAR), crossing('BBBUSDT', 'delta_surge_sell', BAR, -1), crossing('AAAUSDT', 'volume_spike_buy', BAR - 300)] });
  assert.equal(s.screener.tick(), null, 'three seconds after the close is too early: Binance may not have closed the bar');
  s.set((BAR + 300 + 9) * 1000);
  const r = await s.screener.tick();
  assert.deepEqual(r, { bar_time: BAR, screened: 2, ok: 2, failed: 0, crossings: 2 }, 'the crossing from the bar before is not this bar\'s');
  assert.deepEqual(await s.screener.runOnce(), { skipped: 'already screened', bar_time: BAR });
  assert.equal(s.screens, 1);
  assert.equal(statSync(join(s.dir, 'flow-screener.sqlite')).mode & 0o777, 0o600);
  const rep = s.desk.reputation.reputation({ source: 'screener' }).triggers;
  assert.deepEqual(rep.map(x => [x.trigger, x.hits, x.pending]).sort(), [['flow-v1:delta_surge_buy:5m', 1, 1], ['flow-v1:delta_surge_sell:5m', 1, 1]]);
  assert.deepEqual(rep.find(x => x.trigger.includes('sell')).definition, triggerDefinition('delta_surge_sell', '5m'));
  assert.equal(rep[0].recent[0].at, BAR + 300, 'graded from the bar close, when the crossing was known');
  const recent = await s.screener.flowScreen({});
  assert.equal(recent.kind, 'flow_screen');
  assert.deepEqual(recent.crossings.map(c => [c.symbol, c.name]).sort(), [['AAAUSDT', 'delta_surge_buy'], ['BBBUSDT', 'delta_surge_sell']]);
  assert.equal(recent.crossings[0].reputation.pending, 1, 'each crossing shows its trigger record');
  assert.deepEqual(s.desk.summaries().flow_crossings_1h, 2, 'the desk header counts recent crossings');
  const ideas = await s.desk.ideas.tools().find(x => x.name === 'propose_ideas').handler({ focus: 'flow' });
  assert.equal(ideas.ideas.length, 2);
  assert.ok(ideas.ideas.every(i => i.kind === 'flow_crossing'));
});

test('a failed screen is recorded with its error and the bar is not screened twice', async t => {
  const s = setup(t, { crossings: () => { throw new Error('Binance returned HTTP 429'); } });
  s.set((BAR + 300 + 9) * 1000);
  const r = await s.screener.runOnce();
  assert.match(r.error, /429/);
  assert.equal((await s.screener.flowScreen({})).last_run.error, 'Binance returned HTTP 429');
  assert.equal((await s.screener.runOnce()).skipped, 'already screened');
});

test('flow_watch makes a flow watch carrying its frozen preset; its alert is a hit of that preset graded on the pair', async t => {
  const s = setup(t, { crossings: () => [] });
  const tool = s.desk.tools().find(x => x.name === 'flow_watch');
  assert.ok(tool, 'flow_watch is a desk tool');
  const created = await tool.handler({ symbol: 'sol', trigger: 'delta_surge_sell', interval: '15m' });
  assert.equal(created.watch.kind, 'flow');
  assert.deepEqual([created.watch.spec.trigger, created.watch.spec.direction, created.watch.spec.horizon_minutes, created.watch.every_minutes], ['flow-v1:delta_surge_sell:15m', -1, 180, 15]);
  s.fire(1); s.set((BAR + 300 + 16 * 60) * 1000);
  await s.desk.watches.tick();
  const rep = s.desk.reputation.reputation({ source: 'watch' }).triggers[0];
  assert.equal(rep.trigger, 'flow-v1:delta_surge_sell:15m');
  assert.deepEqual(rep.recent[0].ref, { binance: 'SOLUSDT' });
  await assert.rejects(tool.handler({ symbol: 'sol', trigger: 'nope' }), /trigger must be one of/);
  const registry = s.screener.tools().map(x => [x.name, x.annotations?.readOnlyHint]);
  assert.deepEqual(registry, [['flow_state', true], ['flow_screen', true]]);
});
