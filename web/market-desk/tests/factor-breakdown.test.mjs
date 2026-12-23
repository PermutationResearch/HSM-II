// Factor breakdown (owner, 2026-11-12): a return split into factor contributions and an asset-specific part by one
// deterministic regression, each equity proxy checked against its Fama-French factor (rho, TE). Synthetic prices with
// known exposures; no network.
import test from 'node:test';
import assert from 'node:assert/strict';
import { factorBreakdown, createFactorBreakdown } from '../research/factor-breakdown.mjs';

const N = 200, day0 = Date.parse('2026-01-01T00:00:00Z') / 1000;
// A seeded generator (mulberry32): independent series per seed, the same on every run.
const rng = seed => () => { seed |= 0; seed = (seed + 0x6D2B79F5) | 0; let t = Math.imul(seed ^ (seed >>> 15), 1 | seed); t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t; return ((t ^ (t >>> 14)) >>> 0) / 4294967296 - 0.5; };
const draws = {}, noise = (seed, i) => ((draws[seed] ??= Array.from({ length: N }, rng(seed * 7919)))[i]);
const rets = seed => Array.from({ length: N }, (_, i) => 0.02 * noise(seed, i));
const priceRows = r => { let p = 100; return [{ time: day0, adj_close: p }, ...r.map((x, i) => ({ time: day0 + (i + 1) * 86400, adj_close: (p *= 1 + x) }))]; };

test('the regression recovers known exposures and the parts add up to the total', () => {
  const m = rets(1), s = rets(2), e = rets(3).map(x => x * 0.2), y = m.map((v, i) => 1.5 * v - 0.7 * s[i] + e[i]);
  const keyed = a => new Map(a.map((v, i) => [`d${String(i).padStart(4, '0')}`, v]));
  const r = factorBreakdown({ asset: keyed(y), factors: [{ name: 'market', proxy: 'M', returns: keyed(m) }, { name: 'size', proxy: 'S', returns: keyed(s) }] });
  assert.ok(Math.abs(r.factors[0].exposure - 1.5) < 0.05 && Math.abs(r.factors[1].exposure + 0.7) < 0.05, JSON.stringify(r.factors));
  const sum = r.factors.reduce((a, f) => a + f.contribution_pct, 0) + r.asset_specific_pct;
  assert.ok(Math.abs(sum - r.total_return_pct) < 0.02, 'factor contributions plus the asset-specific part equal the total');
  assert.ok(r.variance_share.factors > 0.9);
});

test('the tool checks each equity proxy against Fama-French and refuses to break a proxy down against itself', async () => {
  const series = { SPY: rets(1), IWM: rets(2), IWD: rets(4), IWF: rets(5), MTUM: rets(6) };
  series.NVDA = series.SPY.map((v, i) => 1.2 * v + 0.01 * noise(7, i) * 0.3);
  const yahoo = { chart: async ({ symbol }) => ({ rows: priceRows(series[symbol]) }) };
  const dates = Array.from({ length: N }, (_, i) => new Date((day0 + (i + 1) * 86400) * 1000).toISOString().slice(0, 10)), map = f => new Map(dates.map((d, i) => [d, f(i)]));
  const french = async () => ({ 'Mkt-RF': map(i => series.SPY[i] * 100), RF: map(() => 0), SMB: map(i => (series.IWM[i] - series.SPY[i]) * 100 * 0.9), HML: map(i => noise(9, i)), Mom: map(i => (series.MTUM[i] - series.SPY[i]) * 100) });
  const tool = createFactorBreakdown({ yahoo, french, now: () => (day0 + (N + 1) * 86400) * 1000 });
  const r = await tool.handler({ symbol: 'NVDA', window_days: 120 });
  const check = name => r.factors.find(f => f.name === name).reference_check;
  assert.equal(check('market').status, 'pass');
  assert.equal(check('market').rho, 1);
  assert.equal(check('value').status, 'fail', 'a proxy that does not track its reference fails');
  assert.deepEqual(r.unverified_factors, ['value']);
  assert.ok(Math.abs(r.factors.find(f => f.name === 'market').exposure - 1.2) < 0.1);
  assert.equal(r.chart.dates.length, r.days);
  await assert.rejects(tool.handler({ symbol: 'SPY' }), /itself the market factor proxy/);
});

const studyPrices = () => {
  const returns = { SPY: rets(1), IWM: rets(2), IWD: rets(4), IWF: rets(5), MTUM: rets(6) };
  returns.NVDA = returns.SPY.map((v, i) => 1.2 * v + 0.003 * noise(7, i));
  return Object.fromEntries(Object.entries(returns).map(([symbol, values]) => [symbol, priceRows(values)]));
};
const missingReference = async () => { throw new Error('reference fixture unavailable'); };

test('factor studies exclude returns spanning different price intervals', async () => {
  const prices = studyPrices(), missingAsset = N - 5, missingProxy = N - 9;
  const yahoo = { chart: async ({ symbol }) => ({ rows: prices[symbol].filter((_, i) => !(symbol === 'NVDA' && i === missingAsset) && !(symbol === 'IWD' && i === missingProxy)) }) };
  const result = await createFactorBreakdown({ yahoo, french: missingReference, now: () => (day0 + (N + 1) * 86400) * 1000 }).handler({ symbol: 'NVDA', window_days: 120 });
  for (const index of [missingAsset, missingAsset + 1, missingProxy, missingProxy + 1]) {
    const date = new Date((day0 + index * 86400) * 1000).toISOString().slice(0, 10);
    assert.ok(!result.chart.dates.includes(date), `a missing session or a return spanning it must not enter the regression: ${date}`);
  }
  assert.equal(result.coverage.calendar_source, 'SPY');
  assert.equal(result.coverage.excluded_interval_returns_by_symbol.NVDA, 1);
  assert.equal(result.coverage.excluded_interval_returns_by_symbol.IWD, 1);
  assert.equal(result.coverage.shared_return_days, result.days);
});

test('an equity study identifies unavailable checks and the units and limits of its figures', async () => {
  const prices = studyPrices(), yahoo = { chart: async ({ symbol }) => ({ rows: prices[symbol] }) };
  const result = await createFactorBreakdown({ yahoo, french: missingReference, volatility: async () => null, now: () => (day0 + (N + 1) * 86400) * 1000 }).handler({ symbol: 'NVDA' });
  assert.deepEqual(result.unchecked_factors, ['market', 'size', 'value', 'momentum']);
  assert.match(result.reference_note, /reference fixture unavailable/);
  assert.match(result.volatility_note, /unavailable/i);
  assert.match(result.units.total_return_pct, /arithmetic sum.*not compounded/i);
  assert.ok(result.limits.some(note => /not causal/i.test(note)));
  assert.ok(result.factors.every(f => f.reference_check.status === 'not_checked'));
});
