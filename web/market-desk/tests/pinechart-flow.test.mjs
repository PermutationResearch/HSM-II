// The Pinechart flow facade on synthetic bars, computed by the operator's real Pinechart order-flow code: metrics,
// preset crossings, the value area, footprint imbalances, a screen that survives a bad symbol, and the Binance fallback.
import test from 'node:test';
import assert from 'node:assert/strict';
import { homedir } from 'node:os';
import { join } from 'node:path';
import { createNumericReferences } from '../../research/core/grounded-numbers.mjs';
import { loadFlowEngine, flowMetrics, evaluateTriggers, profileOf, footprintOf, createPinechartFlow, FLOW_TRIGGERS, triggerKey, triggerDefinition } from '../research/pinechart-flow.mjs';

const PROJECT = process.env.PINECHART_RESEARCH_PROJECT || join(homedir(), 'pinechart');
const engine = await loadFlowEngine(PROJECT);
const T0 = 1_794_000_000;
const bar = (i, { close = 100 + 0.05 * Math.sin(i), vbuy = 10 + Math.sin(i * 1.7), vsell = 10 - Math.sin(i * 1.3), spread = 0.2 } = {}) =>
  ({ time: T0 + i * 300, open: close, high: close + spread / 2, low: close - spread / 2, close, vbuy, vsell, pv: (vbuy + vsell) * close, quoteDelta: (vbuy - vsell) * close, count: 100 });
const quiet = n => Array.from({ length: n }, (_, i) => bar(i));

test('the engine is Pinechart\'s own order-flow code, every file fingerprinted', () => {
  assert.deepEqual(engine.fingerprint.files.map(f => f.path), ['src/orderflow/delta.ts', 'src/orderflow/avwap.ts', 'src/orderflow/profile.ts', 'src/orderflow/footprint.ts', 'src/core.ts', 'src/config.ts']);
  assert.ok(engine.fingerprint.files.every(f => /^[a-f0-9]{64}$/.test(f.sha256)));
  assert.match(engine.fingerprint.sha256, /^[a-f0-9]{64}$/);
  assert.equal(typeof engine.delta.flowSeries, 'function');
});

test('a taker-buy surge on the last bar is a crossing; the quiet bar before it fired nothing', () => {
  const bars = [...quiet(60), bar(60, { vbuy: 60, vsell: 5 })];
  const m = flowMetrics(engine, bars);
  assert.equal(m.delta, Math.round(55 * bars[60].close * 100) / 100, 'delta is the bar\'s quote taker delta');
  assert.ok(m.delta_z > 3, `delta z ${m.delta_z}`);
  assert.equal(m.delta_share, Math.round(55 / 65 * 1e4) / 1e4);
  const ev = evaluateTriggers(engine, bars);
  assert.deepEqual([ev.triggers.delta_surge_buy.fires, ev.triggers.delta_surge_buy.crossing], [true, true]);
  assert.equal(ev.triggers.delta_surge_sell.fires, false);
  const after = evaluateTriggers(engine, [...bars, bar(61, { vbuy: 61, vsell: 5 })]);
  assert.deepEqual([after.triggers.delta_surge_buy.fires, after.triggers.delta_surge_buy.crossing], [true, false], 'still firing on the next bar is not a new crossing');
  assert.equal(flowMetrics(engine, quiet(49)), null, 'fewer bars than the window gives no metrics');
});

test('a close above the prior value area crosses up; price falling under net taker buying is a bullish divergence', () => {
  const bars = [...quiet(60), bar(60, { close: 103 })];
  assert.deepEqual([evaluateTriggers(engine, bars).triggers.value_area_break_up.crossing, evaluateTriggers(engine, bars).triggers.value_area_break_down.fires], [true, false]);
  const falling = Array.from({ length: 61 }, (_, i) => bar(i, { close: 100 * (1 - 0.0008 * i), vbuy: 12, vsell: 8 }));
  const ev = evaluateTriggers(engine, falling);
  assert.ok(ev.metrics.price_change_24 <= -0.01 && ev.metrics.cvd_share_24 >= 0.1, JSON.stringify(ev.metrics));
  assert.equal(ev.triggers.cvd_divergence_bull.fires, true);
  assert.equal(ev.triggers.cvd_divergence_bull.crossing, false, 'it fired on the bar before too, so it is not a crossing');
  const selling = Array.from({ length: 61 }, (_, i) => bar(i, { close: 100 * (1 - 0.0008 * i), vbuy: 8, vsell: 12 }));
  assert.equal(evaluateTriggers(engine, selling).triggers.cvd_divergence_bull.fires, false, 'price falling with net selling is not a divergence');
});

test('the profile puts the point of control where volume traded and spans the 70% value area', () => {
  const bars = [...quiet(40), ...Array.from({ length: 8 }, (_, i) => bar(40 + i, { close: 101.05, vbuy: 200, vsell: 200, spread: 0.1 }))];
  const p = profileOf(engine, bars);
  assert.ok(Math.abs(p.poc_price - 101.05) <= p.step, `poc ${p.poc_price} step ${p.step}`);
  assert.ok(p.value_area_low_price <= 101 && p.value_area_high_price >= 101.1, `${p.value_area_low_price}-${p.value_area_high_price}`);
  assert.equal(p.exact, false, 'no footprint: spread over bar ranges');
});

test('footprint: stacked buy imbalances and the point of control from Pinechart\'s rebin, imbalances and stacked', () => {
  const levels = new Map([[200, [1, 1]], [201, [30, 1]], [202, [30, 1]], [203, [30, 1]], [204, [30, 1]], [205, [90, 1]]]);
  const fp = footprintOf(engine, { time: T0, levels }, 0.5);
  assert.deepEqual(fp.stacked_buy, [{ from: 100.5, to: 103 }]);
  assert.deepEqual(fp.stacked_sell, []);
  assert.equal(fp.poc_price, 102.75);
  assert.equal(fp.buy_imbalances, 5);
  assert.equal(footprintOf(engine, { time: T0, levels: new Map() }, 0.5), null);
});

test('flow_state without a core falls back to Binance klines and says the footprint is unavailable; a screen survives a bad symbol', async () => {
  const surge = [...quiet(99), bar(99, { vbuy: 60, vsell: 5 })], calm = quiet(100), asked = [];
  const binance = { flowBars: async ({ symbol, interval, limit }) => { asked.push([symbol, interval, limit]); return { bars: symbol === 'AAAUSDT' ? surge : calm }; } };
  const flow = createPinechartFlow({ project: PROJECT, binance, useCore: false, now: () => (T0 + 200 * 300) * 1000 });
  const s = await flow.flowState({ symbol: 'aaa', interval: '5m' });
  assert.equal(s.source, 'binance_klines');
  assert.equal(s.footprint.available, false);
  assert.match(s.footprint.reason, /npm run core/);
  assert.match(s.footprint.reason, /\(not asked\)/, 'with the core turned off it is not consulted');
  assert.equal(s.rows.length, 48);
  assert.equal(s.triggers.find(t => t.name === 'delta_surge_buy').key, 'flow-v1:delta_surge_buy:5m');
  assert.ok(s.triggers.find(t => t.name === 'delta_surge_buy').crossing);
  assert.equal(s.engine, engine.fingerprint.sha256);
  const cited = createNumericReferences().add('flow_state', s).map(r => r.path);
  for (const path of ['profile.value_area_low_price', 'profile.value_area_high_price', 'profile.poc_price', 'cvd_net_quote', 'metrics.delta_z', 'metrics.close'])
    assert.ok(cited.includes(path), `an answer can cite ${path} (the agent hands out 30 references per result)`);
  const r = await flow.screen({ symbols: ['AAA', 'BBBUSDT', 'not a symbol!'], interval: '5m' });
  assert.deepEqual([r.screened, r.ok, r.failed.length], [3, 2, 1]);
  assert.deepEqual([...new Set(r.crossings.map(c => c.symbol))], ['AAAUSDT']);
  const c = r.crossings.find(x => x.name === 'delta_surge_buy');
  assert.deepEqual([c.trigger, c.direction, c.horizon_minutes, c.cost_bps, c.bar_time], ['flow-v1:delta_surge_buy:5m', 1, 60, 10, surge.at(-1).time]);
  assert.equal(await flow.watchValue({ symbol: 'AAA', interval: '5m', trigger: 'flow-v1:delta_surge_buy:5m' }), 1);
  assert.equal(await flow.watchValue({ symbol: 'BBB', interval: '5m', trigger: 'delta_surge_buy' }), 0);
  await assert.rejects(flow.watchValue({ symbol: 'BBB', interval: '5m', trigger: 'nope' }), /trigger must be one of/);
  await assert.rejects(flow.flowState({ symbol: 'BBB', interval: '2m' }), /interval must be one of/);
});

test('a trigger definition is frozen under a versioned key', () => {
  assert.equal(triggerKey('delta_surge_sell', '15m'), 'flow-v1:delta_surge_sell:15m');
  assert.deepEqual(triggerDefinition('delta_surge_sell', '15m'), { version: 'flow-v1', trigger: 'delta_surge_sell', interval: '15m', rule: FLOW_TRIGGERS.delta_surge_sell.rule, direction: -1, window_bars: 48, divergence_bars: 24, horizon_minutes: 180, cost_bps: 10 });
});
