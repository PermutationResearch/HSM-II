// Series studies: features use only past closes, the rule search reports holdout and how many rules it tried, the
// backtest enters after the signal bar, correlation finds which series leads, and a frozen hypothesis is graded only
// on bars after its freeze.
import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { backtest, correlation, features, labelStats, regimes, ruleSearch, scoreRule } from '../series/series-compute.mjs';
import { createSeriesResearch } from '../series/series-research.mjs';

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
  assert.equal(s.train.n + s.holdout.n, 290, 'five training outcomes cross the holdout boundary');
});

test('holdout prices cannot change training labels or rule selection', () => {
  const rows = planted(300), cut = 210, changed = rows.map((r, i) => i < cut ? r : { ...r, close: r.close * 0.1 });
  const rule = [{ feature: 'ret_1', op: '>', value: -100 }];
  assert.deepEqual(labelStats(rows).train, labelStats(changed).train);
  assert.deepEqual(scoreRule(rows, { rule }).train, scoreRule(changed, { rule }).train);
  assert.deepEqual(ruleSearch(rows).rules.map(r => r.rule), ruleSearch(changed).rules.map(r => r.rule));
});

test('scoring the planted rule shows lift on holdout; the search finds a ret_5 rule and says how many it tried', () => {
  const rows = planted(), s = scoreRule(rows, { rule: [{ feature: 'ret_5', op: '<=', value: -3 }], horizon: 5 });
  assert.ok(s.holdout.n > 10 && s.holdout.lift > 1.3, `holdout lift ${s.holdout.lift}`);
  const r = ruleSearch(rows, { horizon: 5 });
  assert.ok(r.trials > 40);
  assert.ok(r.rules[0].holdout.lift > 1, 'the best train rule holds up on holdout here');
  assert.ok(r.rules.some(x => x.rule.some(c => c.feature === 'ret_5' || c.feature === 'ret_1' || c.feature === 'rsi_14')));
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

test('intraday correlation uses one final observation per UTC day', () => {
  const rows = Array.from({ length: 72 }, (_, i) => ({ time: i * 3600, close: 100 + i }));
  assert.equal(correlation(rows, rows).shared_points, 3);
});

test('a stale series cannot grade observations that predate the freeze', async t => {
  const home = mkdtempSync(join(tmpdir(), 'hyp-stale-')), db = new DatabaseSync(join(home, 'h.sqlite'));
  t.after(() => { db.close(); rmSync(home, { recursive: true, force: true }); });
  let rows = planted(150), clock = 200 * D * 1000;
  const research = createSeriesResearch({ db, now: () => clock, load: async () => ({ series_id: 'test', rows }) });
  const h = await research.freeze({ statement: 'A sufficiently long hypothesis', rule: [{ feature: 'ret_1', op: '>', value: -100 }], horizon: 1, min_samples: 5 });
  rows = planted(190);
  const grade = await research.grade({ id: h.id });
  assert.equal(grade.out_of_sample.bars, 0);
  assert.equal(grade.status, 'pending');
});

test('a degenerate base rate does not produce a negative hypothesis verdict', async t => {
  const home = mkdtempSync(join(tmpdir(), 'hyp-base-')), db = new DatabaseSync(join(home, 'h.sqlite'));
  t.after(() => { db.close(); rmSync(home, { recursive: true, force: true }); });
  let rows = Array.from({ length: 150 }, (_, i) => ({ time: i * D, close: 100 + i })), clock = 150 * D * 1000;
  const research = createSeriesResearch({ db, now: () => clock, load: async () => ({ series_id: 'test', rows }) });
  const h = await research.freeze({ statement: 'A sufficiently long hypothesis', rule: [{ feature: 'ret_1', op: '>', value: -100 }], horizon: 1, min_samples: 5 });
  rows = Array.from({ length: 170 }, (_, i) => ({ time: i * D, close: 100 + i })); clock = 170 * D * 1000;
  assert.equal((await research.grade({ id: h.id })).status, 'inconclusive');
});

test('an unfinished outcome candle is not graded', async t => {
  const home = mkdtempSync(join(tmpdir(), 'hyp-open-')), db = new DatabaseSync(join(home, 'h.sqlite'));
  t.after(() => { db.close(); rmSync(home, { recursive: true, force: true }); });
  let rows = planted(150), clock = 150 * D * 1000;
  const research = createSeriesResearch({ db, now: () => clock, load: async () => ({ series_id: 'test', interval: '1d', rows }) });
  const h = await research.freeze({ statement: 'A sufficiently long hypothesis', rule: [{ feature: 'ret_1', op: '>', value: -100 }], horizon: 1, min_samples: 5 });
  rows = planted(155); clock = 154.5 * D * 1000;
  assert.equal((await research.grade({ id: h.id })).out_of_sample.bars, 2);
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

test('daily correlation observations are timestamped after the UTC day completes', () => {
  const rows = Array.from({ length: 72 }, (_, i) => ({ time: i * 3600, close: 100 + i }));
  const result = correlation(rows, rows, { window: 2 });
  assert.equal(result.rolling.length, 1);
  assert.equal(result.rolling[0].time, 3 * D);
});

test('hypothesis grading excludes signal and outcome bars not yet available', async t => {
  const home = mkdtempSync(join(tmpdir(), 'hyp-available-')), db = new DatabaseSync(join(home, 'h.sqlite'));
  t.after(() => { db.close(); rmSync(home, { recursive: true, force: true }); });
  let rows = planted(150), clock = 150 * D * 1000;
  const research = createSeriesResearch({ db, now: () => clock, load: async () => ({ series_id: 'test', interval: '1d', rows }) });
  const h = await research.freeze({ statement: 'A sufficiently long hypothesis', rule: [{ feature: 'ret_1', op: '>', value: -100 }], horizon: 1, min_samples: 5 });
  rows = planted(155); clock = 156 * D * 1000;
  const baseline = (await research.grade({ id: h.id })).out_of_sample.bars;
  rows[152].available_at = 157 * D;
  const delayed = (await research.grade({ id: h.id })).out_of_sample.bars;
  assert.equal(delayed, baseline - 2, 'the delayed bar is excluded as both outcome and signal');
});

test('a backtest reports the last 30% of the bars on their own, so a rule that only worked earlier shows it', () => {
  // First 140 bars: an 8% drop is followed by a rise. Last 60 bars: a 9% drop is followed by more falling.
  const rows = Array.from({ length: 200 }, (_, i) => ({ time: i * D, close: i < 140 ? 100 + (i % 10) : i % 10 === 0 ? 110 : i % 10 === 1 ? 100 : 100 - (i % 10) }));
  const b = backtest(rows, { rule: [{ feature: 'ret_1', op: '<=', value: -5 }], hold: 3, fee_bps: 0 });
  assert.ok(b.total_return_pct > 0, `full history looks good: ${b.total_return_pct}%`);
  assert.equal(b.holdout.from_time, 140 * D);
  assert.equal(b.holdout.trades, 6, 'signals at bars 141, 151, … 191');
  assert.equal(b.holdout.win_rate, 0);
  assert.ok(b.holdout.total_return_pct < 0, `the unseen part loses: ${b.holdout.total_return_pct}%`);
  assert.equal(b.holdout.buy_hold_return_pct, Math.round((rows.at(-1).close / rows[140].close - 1) * 10000) / 100);
});

test('a hypothesis is graded on outcomes that do not overlap, so pure noise is called supported about 5% of the time', async () => {
  // A seeded random walk with no drift: any rule fixed in advance has no edge on it.
  const walk = (seed, n) => {
    let s = seed >>> 0, p = 100;
    const uniform = () => { s = (s + 0x6D2B79F5) >>> 0; let t = s; t = Math.imul(t ^ (t >>> 15), t | 1); t ^= t + Math.imul(t ^ (t >>> 7), t | 61); return ((t ^ (t >>> 14)) >>> 0) / 4294967296; };
    return Array.from({ length: n }, (_, i) => { p *= Math.exp(0.02 * Math.sqrt(-2 * Math.log(1 - uniform())) * Math.cos(2 * Math.PI * uniform())); return { time: i * D, close: p }; });
  };
  const db = new DatabaseSync(':memory:');
  let rows = [], clock = 0;
  const research = createSeriesResearch({ db, now: () => clock, load: async () => ({ series_id: 'crypto:test:N:1d', symbol: 'N', interval: '1d', source: 'fixture', stored: false, rows }) });
  let supported = 0, graded = 0, skipped = 0;
  for (let seed = 1; seed <= 200; seed += 1) {
    const all = walk(seed, 1000);
    rows = all.slice(0, 600); clock = (599 * D + 3600) * 1000;
    const h = await research.freeze({ statement: `An oversold bar on a random walk, seed ${seed}`, rule: [{ feature: 'rsi_14', op: '<=', value: 35 }], horizon: 5, min_samples: 5 });
    rows = all; clock = (1030 * D) * 1000;
    const g = await research.grade({ id: h.id });
    skipped += g.out_of_sample.overlapping_fires_skipped;
    if (g.status !== 'pending') { graded += 1; if (g.status === 'supported') supported += 1; }
  }
  db.close();
  assert.ok(graded >= 190, `${graded} of 200 walks had enough fires to grade`);
  assert.ok(skipped > 0, 'adjacent fires share an outcome window and are skipped');
  // Counting every fire called 37 of 200 supported (19%); the test's own level is 5%, 10 of 200.
  assert.ok(supported <= 18, `${supported} of ${graded} noise hypotheses were called supported`);
});
