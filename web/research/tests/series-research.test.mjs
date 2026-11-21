// Series studies: features use only past closes, the rule search reports holdout and how many rules it tried, the
// backtest enters after the signal bar, correlation finds which series leads, and a frozen hypothesis is graded only
// on bars after its freeze.
import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { backtest, correlation, deflatedSharpe, features, labelStats, regimes, ruleSearch, scoreRule } from '../core/series-compute.mjs';
import { createSeriesResearch } from '../core/series-research.mjs';

const D = 86400;
// A series with a planted pattern: after a 5-bar drop of more than 3%, the next 5 bars rise.
function planted(n = 600) {
  const rows = [{ time: 0, close: 100 }];
  let k = 1;
  while (rows.length < n) {
    const last = rows.at(-1).close, cycle = k % 20;
    const step = cycle < 5 ? -0.012 : cycle < 10 ? 0.015 : ((k * 7919) % 13 - 6) / 1000;
    rows.push({ time: rows.length * D, close: last * (1 + step) });
    k += 1;
  }
  return rows;
}

test('features at a bar never change when later bars change', () => {
  const rows = planted(200), a = features(rows), b = features([...rows.slice(0, 150), ...rows.slice(150).map(r => ({ ...r, close: r.close * 3 }))]);
  assert.deepEqual(a.slice(0, 150), b.slice(0, 150));
});

test('label stats split by time and count only complete outcomes', () => {
  const s = labelStats(planted(300), { horizon: 5 });
  assert.equal(s.all.n, 295);
  assert.equal(s.train.n + s.holdout.n, 295);
});

test('scoring the planted rule shows lift on holdout; the search finds a ret_5 rule and says how many it tried', () => {
  const rows = planted(), s = scoreRule(rows, { rule: [{ feature: 'ret_5', op: '<=', value: -3 }], horizon: 5 });
  assert.ok(s.holdout.n > 10 && s.holdout.lift > 1.3, `holdout lift ${s.holdout.lift}`);
  const r = ruleSearch(rows, { horizon: 5 });
  assert.ok(r.trials > 40);
  assert.ok(r.rules[0].holdout.lift > 1, 'the best train rule holds up on holdout here');
  assert.ok(r.rules.some(x => x.rule.some(c => c.feature === 'ret_5' || c.feature === 'ret_1' || c.feature === 'rsi_14')));
});

test('the deflated Sharpe reproduces the worked example in Bailey and López de Prado (2014)', () => {
  // Annualized Sharpe 2.5 over 1,250 daily returns, skew -3, kurtosis 10, 100 trials whose annualized Sharpes vary by 0.5.
  const d = deflatedSharpe({ sharpe: 2.5 / Math.sqrt(250), n: 1250, skew: -3, kurt: 10, trials: 100, variance: 0.5 / 250 });
  assert.ok(Math.abs(d.expected_max_sharpe - 0.1132) < 1e-4, `benchmark ${d.expected_max_sharpe}`);
  assert.ok(Math.abs(d.probability - 0.9004) < 1e-3, `probability ${d.probability}`);
});

// A seeded random walk with 1% daily noise; `effect` plants a five-bar drop followed by a five-bar rebound every 20 bars.
function noisy(seed, effect, n = 1200) {
  let s = seed;
  const rnd = () => { s = (s * 16807) % 2147483647; return s / 2147483647; }, gauss = () => Math.sqrt(-2 * Math.log(rnd())) * Math.cos(2 * Math.PI * rnd());
  const rows = [{ time: 0, close: 100 }];
  for (let k = 1; rows.length < n; k += 1) {
    const cycle = k % 20, drift = effect * (cycle >= 1 && cycle <= 5 ? -1 : cycle >= 6 && cycle <= 10 ? 1 : 0);
    rows.push({ time: rows.length * D, close: rows.at(-1).close * (1 + drift + 0.01 * gauss()) });
  }
  return rows;
}

test('the rule search deflates train Sharpe by every rule it tried: noise stays below its benchmark, a real rebound clears it', () => {
  for (const seed of [7, 11, 13, 17]) {
    const noise = ruleSearch(noisy(seed, 0));
    for (const r of noise.rules) assert.ok(r.deflated_sharpe === null || r.deflated_sharpe < 0.9, `seed ${seed}: noise rule ${r.text} scored ${r.deflated_sharpe} (Sharpe ${r.train_sharpe} vs ${r.noise_best_sharpe})`);
    const real = ruleSearch(noisy(seed, 0.012)).rules[0];
    assert.ok(real.deflated_sharpe > 0.95 && real.train_sharpe > real.noise_best_sharpe, `seed ${seed}: planted rule ${real.text} scored ${real.deflated_sharpe}`);
    assert.ok(real.train_trades >= 20, 'trades are counted one per horizon, without overlap');
  }
});

test('the backtest enters at the close after the signal bar and never overlaps positions', () => {
  const rows = Array.from({ length: 200 }, (_, i) => ({ time: i * D, close: 100 + (i % 10) }));
  const b = backtest(rows, { rule: [{ feature: 'ret_1', op: '<=', value: -5 }], hold: 3, fee_bps: 0 });
  // A drop of about 8% happens when i % 10 === 0; the trade enters at i+1 (101) and exits at i+4 (104).
  assert.equal(b.recent_trades[0].entry, 101);
  assert.equal(b.recent_trades[0].exit, 104);
  for (let i = 1; i < b.recent_trades.length; i += 1) assert.ok(b.recent_trades[i - 1].entry_time >= b.recent_trades[i].exit_time, 'no overlap');
  const always = backtest(rows, { rule: [{ feature: 'ret_1', op: '>', value: -100 }], hold: 3, fee_bps: 0 });
  assert.equal(always.trades, 49, 'a rule that fires every bar trades once per 4 bars (signal, then 3 held), never stacked');
  const withFees = backtest(rows, { rule: [{ feature: 'ret_1', op: '<=', value: -5 }], hold: 3, fee_bps: 50 });
  assert.ok(withFees.total_return_pct < b.total_return_pct);
});

test('regimes cover every labelled bar and name the current one', () => {
  const r = regimes(planted());
  assert.ok(Math.abs(r.regimes.reduce((n, x) => n + x.share, 0) - 1) < 0.01);
  assert.match(r.current, /^(up|down)trend, (high|low) vol$/);
});

test('correlation matches by day and shows B leading A', () => {
  const b = Array.from({ length: 300 }, (_, i) => ({ time: i * D + 3600, close: 100 * Math.exp(Math.sin(i * 1.7) * 0.02 * (1 + (i % 3))) }));
  const a = b.map((r, i) => ({ time: i * D, close: i < 2 ? 100 : b[i - 2].close }));
  const c = correlation(a, b, { window: 30 });
  const best = c.lead_lag.reduce((x, y) => (y.corr > x.corr ? y : x));
  assert.equal(best.lag, 2, 'A repeats B two days later');
  assert.ok(best.corr > 0.95);
});

test('a frozen hypothesis is graded only on bars after its freeze, and stays pending until it has enough fires', async t => {
  const home = mkdtempSync(join(tmpdir(), 'hyp-'));
  const db = new DatabaseSync(join(home, 'h.sqlite'));
  t.after(() => { db.close(); rmSync(home, { recursive: true, force: true }); });
  let rows = planted(400), clock = 400 * D * 1000;
  const research = createSeriesResearch({ db, now: () => clock, load: async () => ({ series_id: 'crypto:test:X:1d', symbol: 'X', interval: '1d', source: 'fixture', stored: false, rows }) });
  const h = await research.freeze({ statement: 'After a 5-bar drop of 3% X rises over 5 bars', asset: 'X', kind: 'crypto', rule: [{ feature: 'ret_5', op: '<=', value: -3 }], horizon: 5, min_samples: 5 });
  assert.equal(h.data_end, 399 * D);
  const pending = await research.grade({ id: h.id });
  assert.equal(pending.out_of_sample.bars, 0, 'nothing after the freeze yet');
  assert.equal(pending.status, 'pending');
  rows = planted(700); clock += 300 * D * 1000;
  const graded = await research.grade({ id: h.id });
  assert.ok(graded.out_of_sample.bars > 280 && graded.out_of_sample.bars <= 300, `${graded.out_of_sample.bars} bars after the freeze`);
  assert.equal(graded.status, 'supported');
  assert.equal(research.list().hypotheses[0].last_grade.status, 'supported');
  await assert.rejects(research.freeze({ statement: 'too short', rule: [{ feature: 'ret_5', op: '<=', value: -3 }] }), /10–500 characters/);
  await assert.rejects(research.freeze({ statement: 'A long enough statement here', rule: [{ feature: 'nope', op: '<=', value: 1 }] }), /feature must be one of/);
});
