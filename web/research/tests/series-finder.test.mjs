// The candidate finder: transforms use only the past, a condition on another series is read as of the traded bar's
// end and never by date, a position is taken one bar after its signal and pays its costs, the measures are the ones a
// hand calculation gives, the search picks its thresholds and its ranking from the training window alone, and the
// same data gives the same bytes. Everything runs on rows built here; nothing touches the network.
import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { CHECKS, FINDER_VERSION, TRANSFORMS, buyAndHold, candidateId, checkConditions, checkCosts, createFrame, curve, describeConditions, guard, kpis, returns, search, transform, windows } from '../series/finder.mjs';
import { adoptSpec, candidateSpecs } from '../series/adopt-spec.mjs';
import { stamp } from '../series/point-in-time.mjs';
import { createNumericReferences } from '../core/grounded-numbers.mjs';
import { createSeriesResearch } from '../series/series-research.mjs';

const DAY = 86400, START = Date.UTC(2023, 0, 2) / 1000, BAR = { rule: 'period_end', lag_seconds: 0 };
const noise = i => ((i * 7919 + 13) % 101) / 101 - 0.5;                       // deterministic, in [-0.5, 0.5)
const bars = closes => stamp(closes.map((close, i) => ({ time: START + i * DAY, close })), { publication: BAR, observation: 'bar' });
const near = (a, b, eps = 1e-9) => assert.ok(Math.abs(a - b) <= eps, `${a} is not ${b}`);
// A signal series and a traded series that rises by `edge` over the interval two bars after the signal's 20-bar
// z-score was above 1 (one bar to act, one bar held), and otherwise moves on noise with a drift.
function planted(n = 700, { edge = 0.012, size = 0.004, drift = -0.001 } = {}) {
  const signal = Array.from({ length: n }, (_, i) => 50 + 8 * Math.sin(i / 9) + 6 * noise(i * 3)), z = transform(signal, 'zscore', { window: 20, level: true }), closes = [100];
  for (let j = 0; j < n - 1; j += 1) closes.push(closes[j] * (1 + (j >= 1 && z[j - 1] > 1 ? edge : size * noise(j * 5) + drift)));
  return { signal, z, closes };
}

test('transforms use only values up to their own bar, and say nothing until the window is full', () => {
  const v = Array.from({ length: 80 }, (_, i) => 100 + 10 * Math.sin(i / 4) + i / 5), later = [...v.slice(0, 60), ...v.slice(60).map(x => x * 3)];
  for (const name of Object.keys(TRANSFORMS)) {
    const a = transform(v, name, { window: 10 }), b = transform(later, name, { window: 10 });
    assert.deepEqual(a.slice(0, 60), b.slice(0, 60), `${name} at a bar does not change when later bars change`);
    assert.ok(a.slice(0, 9).every(x => x === null), `${name} is null before the window is full`);
    assert.ok(a.slice(10).every(Number.isFinite), `${name} has a value once it is`);
  }
  const gap = [...v]; gap[30] = null;
  assert.ok(transform(gap, 'sma', { window: 5 }).slice(30, 35).every(x => x === null), 'a window holding a missing value has no value');
  assert.equal(transform(gap, 'sma', { window: 5 })[35], (gap[31] + gap[32] + gap[33] + gap[34] + gap[35]) / 5);
});

test('each transform gives the value a hand calculation gives', () => {
  const v = [1, 2, 3, 4, 5, 6];
  near(transform(v, 'sma', { window: 3 })[5], 5);
  near(transform(v, 'zscore', { window: 3 })[5], 1, 1e-12);                       // (6 - 5) / stdev(4, 5, 6)
  assert.equal(transform(v, 'rsi', { window: 3 })[5], 100, 'three rises');
  assert.equal(transform([6, 5, 4, 3], 'rsi', { window: 3 })[3], 0, 'three falls');
  assert.equal(transform([5, 5, 5, 5], 'rsi', { window: 3 })[3], 50, 'no movement');
  near(transform(v, 'percentile', { window: 3 })[5], 100);
  near(transform([3, 1, 2], 'percentile', { window: 3 })[2], 200 / 3);
  near(transform(v, 'sma_diff', { window: 4, fast: 2, level: true })[5], 5.5 - 4.5);
  near(transform(v, 'sma_diff', { window: 4, fast: 2 })[5], (5.5 / 4.5 - 1) * 100, 1e-12);
  near(transform([100, 110, 99, 99], 'volatility', { window: 3 })[3], Math.sqrt((10 ** 2 + 10 ** 2 + 0) / 2), 1e-9);   // changes +10%, -10%, 0%
  near(transform([1, 3, 2, 2], 'volatility', { window: 3, level: true })[3], Math.sqrt(((2 - 1 / 3) ** 2 + (-1 - 1 / 3) ** 2 + (0 - 1 / 3) ** 2) / 2), 1e-12);
  assert.throws(() => transform(v, 'median'), /transform must be one of/);
  assert.throws(() => transform(v, 'sma', { window: 1 }), /window must be/);
  assert.throws(() => transform(v, 'sma_diff', { window: 3, fast: 3 }), /fast must be/);
});

test('conditions are checked and described', () => {
  const [a, b] = checkConditions([{ transform: 'zscore', op: '>', value: 1.5 }, { series: ' DE10Y ', transform: 'sma_diff', window: 60, op: '<=', value: 0 }]);
  assert.deepEqual(a, { series: null, transform: 'zscore', window: 30, op: '>', value: 1.5 });
  assert.deepEqual(b, { series: 'DE10Y', transform: 'sma_diff', window: 60, op: '<=', value: 0, fast: 7 });
  assert.equal(describeConditions([a, b], 'BTC-USD'), 'zscore(BTC-USD, 30) > 1.5 AND sma_diff(DE10Y, 7 vs 60) <= 0');
  for (const [bad, why] of [[[], /one or two conditions/], [[a, a, a], /one or two/], [[{ ...a, op: '<' }], /op must be/], [[{ ...a, transform: 'macd' }], /transform must be/], [[{ ...a, value: NaN }], /finite/], [[{ ...a, window: 5000 }], /window/]]) assert.throws(() => checkConditions(bad), why);
});

test('a condition on another series is read as of the traded bar, by availability and never by date', () => {
  const traded = bars(Array.from({ length: 120 }, (_, i) => 100 + i)), values = Array.from({ length: 120 }, (_, i) => i);
  const rows = values.map((close, i) => ({ time: START + i * DAY, close })), sameDay = stamp(rows, { publication: BAR, observation: 'point' }), nextDay = stamp(rows, { publication: { rule: 'next_observation', utc_seconds: 22 * 3600 }, observation: 'point' });
  const level = { transform: 'sma', window: 2, op: '>', value: 0, series: 'S' };
  const prompt = createFrame({ name: null, rows: traded }, [{ name: 'S', rows: sameDay, level: true }]).column(level), late = createFrame({ name: null, rows: traded }, [{ name: 'S', rows: nextDay, level: true }]).column(level);
  assert.equal(prompt[50], 49.5, 'published the same day: the bar sees its own day');
  assert.equal(late[50], 48.5, 'published the next day: the bar sees the day before, although both rows carry the same date');
  const changed = createFrame({ name: null, rows: traded }, [{ name: 'S', rows: stamp(rows.map((r, i) => (i > 60 ? { ...r, close: 999 } : r)), { publication: BAR, observation: 'point' }), level: true }]).column(level);
  assert.deepEqual(changed.slice(0, 61), prompt.slice(0, 61), 'later values of the other series never change earlier bars');
  const ended = createFrame({ name: null, rows: traded }, [{ name: 'S', rows: sameDay.slice(0, 80), level: true }]).column(level);
  assert.equal(ended[84], 78.5, 'a value a few bars old is still current');
  assert.equal(ended[86], null, 'a value older than five of its own steps is stale, not current');
  assert.throws(() => createFrame({ name: null, rows: traded }).column({ ...level, series: 'MISSING' }), /no series MISSING was loaded/);
});

test('a position is taken one bar after its signal and pays fee, slippage, funding and borrow', () => {
  const rows = bars([100, 110, 121, 121, 110]), signal = [true, true, false, false, false];
  const { r, pos } = returns(rows, signal, checkCosts({ fee_bps: 10, slippage_bps: 5 }));
  assert.deepEqual(pos, [0, 1, 1, 0], 'the signal at the end of bar 0 is held from the close of bar 1');
  near(r[0], 0); near(r[1], 0.10 - 0.0015, 1e-12); near(r[2], 0, 1e-12); near(r[3], -0.0015, 1e-12);
  const carried = returns(rows, signal, checkCosts({ fee_bps: 0, slippage_bps: 0, funding_bps_per_day: 3 })).r;
  near(carried[1], 0.10 - 0.0003, 1e-12); near(carried[3], 0);
  const short = returns(rows, signal, checkCosts({ fee_bps: 0, slippage_bps: 0, funding_bps_per_day: 3, borrow_bps_per_year: 365.25, side: 'short' })).r;
  near(short[1], -0.10 + 0.0003 - 0.0001, 1e-12);
  assert.throws(() => checkCosts({ fee_bps: -1 }), /fee_bps/);
  assert.throws(() => checkCosts({ side: 'flat' }), /side must be/);
});

test('the measures of a window are the ones a hand calculation gives', () => {
  const rows = bars([100, 100, 110, 99, 99, 99, 108.9, 108.9]), signal = [true, true, false, false, true, false, false, false], costs = checkCosts({ fee_bps: 0, slippage_bps: 0 });
  const { r, pos } = returns(rows, signal, costs), all = [0, 1, 2, 3, 4, 5, 6], k = kpis(rows, r, pos, all);
  assert.deepEqual(pos, [0, 1, 1, 0, 0, 1, 0]);
  assert.deepEqual([k.trades, k.hit_rate, k.average_hold_bars, k.pct_time_active], [2, 0.5, 1.5, 42.9], 'two trades: +10% then -10% loses, +10% wins');
  assert.equal(k.total_return_pct, 8.9);
  assert.equal(k.max_drawdown_pct, -10);
  const mean = r.reduce((a, b) => a + b, 0) / 7, sd = Math.sqrt(r.reduce((a, x) => a + (x - mean) ** 2, 0) / 6);
  assert.equal(k.sharpe, Math.round(mean / sd * Math.sqrt(365.25) * 100) / 100, 'mean over deviation of the bar returns, annualized by bars a year');
  assert.equal(buyAndHold(rows, all).total_return_pct, 8.9);
  assert.equal(kpis(rows, r, pos, [0, 1, 5]).trades, 2, 'a gap in the window ends one trade and starts another');
  assert.equal(kpis(rows, r, pos, []), null);
  const paid = returns(rows, signal, checkCosts({ fee_bps: 50, slippage_bps: 50 })), net = kpis(rows, paid.r, paid.pos, all);
  assert.equal(net.total_return_pct, Math.round((1.09 * 0.9 * 0.99 * 1.09 * 0.99 - 1) * 1e4) / 100, 'four changes of position, 1% each, taken from the bar they happen in');
  const points = curve(rows, r, all);
  assert.deepEqual(points[0], { time: rows[0].time, equity: 1, buy_hold: 1 });
  assert.deepEqual(points.at(-1), { time: rows[7].time, equity: 1.089, buy_hold: 1.089 });
  assert.equal(curve(bars(Array.from({ length: 2000 }, (_, i) => 100 + i)), new Array(1999).fill(0), Array.from({ length: 1999 }, (_, i) => i)).length, 250, 'a long curve is thinned, first and last kept');
});

test('three windows: training, validation and a final one set by share or by date; training can start late and skip ranges', () => {
  const rows = bars(Array.from({ length: 501 }, (_, i) => 100 + i)), day = i => new Date((START + i * DAY) * 1000).toISOString().slice(0, 10);
  const plain = windows(rows);
  assert.deepEqual([plain.train.length, plain.validation.length, plain.test.length], [300, 100, 100]);
  assert.deepEqual([plain.train.at(-1), plain.validation[0], plain.validation.at(-1), plain.test[0]], [299, 300, 399, 400], 'in order, with no bar in two windows');
  assert.match(plain.described.rule, /thresholds come from training, rules are ranked on validation, and the final window \(the last 20% of bars\) is only reported/);
  assert.deepEqual([plain.described.validation_from, plain.described.validation_bars], [day(300), 100]);
  assert.deepEqual(windows(rows, { holdout_pct: 10, validation_pct: 30 }).validation.length, 150);
  const dated = windows(rows, { test_from: day(300), test_to: day(349), train_from: day(100), exclude: [{ from: day(150), to: day(159) }] });
  assert.deepEqual([dated.test[0], dated.test.at(-1), dated.validation[0], dated.validation.at(-1), dated.train[0], dated.train.length], [300, 349, 200, 299, 100, 90], 'bars after the final window are in no window');
  assert.ok(!dated.train.some(i => i >= 150 && i <= 159));
  assert.deepEqual(dated.described.excluded, [{ from: day(150), to: day(159) }]);
  assert.throws(() => windows(rows, { holdout_pct: 80 }), /holdout_pct/);
  assert.throws(() => windows(rows, { validation_pct: 60 }), /validation_pct/);
  assert.throws(() => windows(rows, { test_from: 'soon' }), /not a date/);
  assert.throws(() => windows(rows, { test_from: day(495) }), /needs at least 40, 20 and 20/);
  assert.throws(() => windows(bars(Array.from({ length: 60 }, (_, i) => i + 1))), /at least 101/);
});

test('the search fits on training, ranks on validation, counts every rule, and never reads the final window', () => {
  const { signal, closes } = planted(), traded = bars(closes), other = stamp(signal.map((close, i) => ({ time: START + i * DAY, close })), { publication: BAR, observation: 'point' });
  const frame = rows => createFrame({ name: null, rows }, [{ name: 'SIG', rows: other, level: true }]), costs = checkCosts({}), split = windows(traded);
  const options = { series: [null, 'SIG'], transforms: ['zscore', 'percentile'], window: 20, costs, split };
  const found = search(frame(traded), options), top = found.candidates[0];
  assert.equal(found.trials, found.singles + found.pairs);
  assert.equal(found.singles, 2 * 2 * 6, 'two series, two transforms, six thresholds each');
  assert.ok(found.pairs > 0 && found.eligible <= found.trials && found.families <= found.eligible);
  assert.ok(Number.isFinite(found.trial_sharpe_variance) && found.trial_sharpe_variance > 0, 'how much the rules\' Sharpes varied is kept for the deflated Sharpe');
  assert.equal(top.conditions[0].series, 'SIG');
  assert.ok(top.train.sharpe > 3 && top.validation.sharpe > 3 && top.test.sharpe > 3, `the planted rule holds in all three windows (train ${top.train.sharpe}, validation ${top.validation.sharpe}, final ${top.test.sharpe})`);
  assert.ok(top.test.sharpe > buyAndHold(traded, found.used.test).sharpe);
  assert.ok(found.candidates.every((c, i) => !i || c.validation.sharpe <= found.candidates[i - 1].validation.sharpe), 'ranked on the validation window');
  const strip = f => JSON.stringify({ ...f, candidates: f.candidates.map(({ run: _run, ...c }) => c) });
  assert.equal(strip(search(frame(traded), options)), strip(found), 'the same rows give the same bytes');
  // Scramble every close in the final window: no rule, rank, family, training or validation number may move.
  const cut = split.test[0], scrambled = bars(closes.map((c, i) => (i > cut ? c * (1 + 0.3 * noise(i)) : c))), again = search(frame(scrambled), { ...options, split: windows(scrambled) });
  const chosen = f => f.candidates.map(c => [c.conditions, c.train, c.validation, c.family]);
  assert.deepEqual(chosen(again), chosen(found), 'final-window prices change nothing that chooses a rule');
  assert.deepEqual([again.trials, again.families, again.trial_sharpe_variance], [found.trials, found.families, found.trial_sharpe_variance]);
  assert.notDeepEqual(again.candidates.map(c => c.test), found.candidates.map(c => c.test));
  assert.equal(search(frame(traded), { ...options, objective: 'total_return' }).candidates[0].conditions[0].series, 'SIG');
  assert.throws(() => search(frame(traded), { ...options, objective: 'lift' }), /objective must be one of/);
});

test('families: rules that nearly repeat a better one are folded into it, and the guardrail numbers come with each shown rule', () => {
  // Most rules have no edge here (noise with no drift), so the rules' Sharpes vary as they would by luck.
  const { signal, closes } = planted(700, { edge: 0.02, size: 0.012, drift: 0 }), traded = bars(closes), other = stamp(signal.map((close, i) => ({ time: START + i * DAY, close })), { publication: BAR, observation: 'point' });
  const frame = createFrame({ name: null, rows: traded }, [{ name: 'SIG', rows: other, level: true }]), found = search(frame, { series: [null, 'SIG'], transforms: ['zscore', 'percentile'], window: 20, costs: checkCosts({}), split: windows(traded), top: 10 });
  assert.ok(found.families < found.eligible, `${found.eligible} ranked rules fold into ${found.families} families`);
  const top = found.candidates[0], folded = found.candidates.find(c => c.family.members > 1);
  assert.equal(top.conditions[0].series, 'SIG');
  assert.ok(folded && folded.family.also.length >= 1 && folded.family.also.length <= 3, 'a family lists up to three of the rules folded into it');
  assert.ok(found.candidates.every(c => c.family.members >= 1));
  const numbers = guard(top.run, found.used, { trials: found.trials, variance: found.trial_sharpe_variance, seed: 7 });
  assert.deepEqual(Object.keys(numbers), ['deflated_sharpe', 'sharpe_ci95', 'random_entry_percentile', 'clears_checks']);
  assert.ok(numbers.deflated_sharpe > 0.99 && numbers.sharpe_ci95[0] > 0 && numbers.random_entry_percentile > 0.99 && numbers.clears_checks === true, `a real effect clears every check: ${JSON.stringify(numbers)}`);
  assert.deepEqual(guard(top.run, found.used, { trials: found.trials, variance: found.trial_sharpe_variance, seed: 7 }), numbers, 'the same seed gives the same numbers');
  assert.ok(guard(top.run, found.used, { trials: 1e6, variance: found.trial_sharpe_variance, seed: 7 }).deflated_sharpe <= numbers.deflated_sharpe, 'more rules tried never raise the deflated Sharpe');
  assert.deepEqual(CHECKS, { deflated_sharpe_at_least: 0.95, random_entry_percentile_at_least: 0.95, sharpe_interval_low_above: 0 });
});

test('cleaning is explicit: drop judges only bars where every searched series has a value, keep uses them all', () => {
  const { signal, closes } = planted(), traded = bars(closes), late = stamp(signal.map((close, i) => ({ time: START + i * DAY, close })).slice(300), { publication: BAR, observation: 'point' });
  const frame = () => createFrame({ name: null, rows: traded }, [{ name: 'SIG', rows: late, level: true }]), options = { series: [null, 'SIG'], transforms: ['zscore'], window: 20, costs: checkCosts({}), split: windows(traded) };
  const dropped = search(frame(), options), kept = search(frame(), { ...options, cleaning: 'keep' });
  assert.equal(dropped.cleaning, 'drop');
  assert.ok(dropped.dropped_bars >= 319, `${dropped.dropped_bars} bars before the other series had a full window were left out`);
  assert.equal(dropped.used.train.length + dropped.used.validation.length + dropped.used.test.length + dropped.dropped_bars, 699);
  assert.equal(kept.dropped_bars, 0);
  assert.equal(kept.used.train.length, options.split.train.length);
  assert.throws(() => search(frame(), { ...options, cleaning: 'guess' }), /cleaning must be drop or keep/);
  assert.throws(() => search(createFrame({ name: null, rows: traded }, [{ name: 'SIG', rows: late.slice(360), level: true }]), options), /after cleaning.*Use fewer series/);
});

test('a candidate id names the rule, its costs, its data and the code version', () => {
  const conditions = checkConditions([{ series: 'SIG', transform: 'zscore', op: '>', value: 1 }]), base = { conditions, traded: 'crypto:coinbase:BTC-USD:1d', costs: checkCosts({}), hashes: ['b'.repeat(64), 'a'.repeat(64)] };
  const id = candidateId(base);
  assert.match(id, /^cand_[0-9a-f]{16}$/);
  assert.equal(candidateId({ ...base, hashes: [...base.hashes].reverse() }), id, 'the order the series were loaded in does not matter');
  for (const other of [{ ...base, hashes: ['c'.repeat(64), 'a'.repeat(64)] }, { ...base, costs: checkCosts({ fee_bps: 20 }) }, { ...base, conditions: checkConditions([{ series: 'SIG', transform: 'zscore', op: '>', value: 1.1 }]) }, { ...base, traded: 'crypto:coinbase:ETH-USD:1d' }]) assert.notEqual(candidateId(other), id);
  assert.match(FINDER_VERSION, /^finder-\d+$/);
});

test('the tools: a search returns typed candidates, a backtest returns the curve beside buy and hold, the older forms still work', async t => {
  const home = mkdtempSync(join(tmpdir(), 'finder-')), db = new DatabaseSync(join(home, 'h.sqlite'));
  t.after(() => { db.close(); rmSync(home, { recursive: true, force: true }); });
  const { signal, closes } = planted(), traded = bars(closes), other = stamp(signal.map((close, i) => ({ time: START + i * DAY, close })), { publication: BAR, observation: 'point' });
  const data = (id, status) => ({ series_id: id, source: 'fixture', units: 'USD', as_of: 1, rows: 700, content_hash: id.length.toString(16).padStart(64, '0'), publication: BAR, revision: { behavior: status === 'no' ? 'revised' : 'final' }, point_in_time: { status, note: '' } });
  const asked = [], load = async a => { asked.push(a); if (a.asset === 'SIG') return { series_id: 'rate:fixture:SIG:1d', kind: 'rate', symbol: 'SIG', interval: '1d', source: 'fixture', stored: false, rows: other, data: data('rate:fixture:SIG:1d', 'no') };
    if (a.asset === 'NOPE') throw new Error('Yahoo returned HTTP 404 for NOPE'); return { series_id: 'crypto:fixture:BTC-USD:1d', kind: 'crypto', symbol: 'BTC-USD', interval: '1d', source: 'fixture', stored: false, rows: traded, data: data('crypto:fixture:BTC-USD:1d', 'yes') }; };
  const research = createSeriesResearch({ load, db, now: () => (START + 800 * DAY) * 1000 }), tool = name => research.tools().find(x => x.name === name).handler;
  const args = { asset: 'BTC', signals: ['SIG'], transforms: ['zscore', 'percentile'], window: 20 };
  const found = await tool('series_rule_search')(args);
  assert.deepEqual([found.kind, found.label, found.objective, found.code_version], ['series_rule_search', 'candidates', 'sharpe', FINDER_VERSION]);
  assert.equal(found.trials, found.searched.singles + found.searched.pairs);
  assert.deepEqual(found.costs, { fee_bps: 10, slippage_bps: 5, funding_bps_per_day: 0, borrow_bps_per_year: 0, side: 'long' });
  assert.equal(found.windows.train_bars + found.windows.validation_bars + found.windows.test_bars, 699);
  assert.ok(found.families >= found.rules.length && found.guardrails.checks.deflated_sharpe_at_least === 0.95);
  assert.ok(found.rules.length >= 1 && found.rules.length <= 5);
  const best = found.rules[0];
  assert.match(best.id, /^cand_[0-9a-f]{16}$/);
  for (const part of [best.train, best.validation, best.holdout]) assert.deepEqual(Object.keys(part), ['bars', 'total_return_pct', 'return_per_year_pct', 'sharpe', 'max_drawdown_pct', 'trades', 'hit_rate', 'average_hold_bars', 'pct_time_active']);
  assert.equal(best.out_of_sample, 'holdout');
  assert.match(best.family.id, /^fam_[0-9a-f]{8}$/);
  assert.ok(best.family.members >= 1 && best.family.also.every(x => typeof x === 'string'));
  assert.ok(best.deflated_sharpe >= 0 && best.deflated_sharpe <= 1 && best.sharpe_ci95.length === 2 && best.sharpe_ci95[0] <= best.sharpe_ci95[1] && best.random_entry_percentile >= 0 && best.random_entry_percentile <= 1);
  assert.equal(typeof best.clears_checks, 'boolean');
  assert.deepEqual([found.top_id, found.top_text, found.top_holdout_sharpe, found.top_sharpe_ci95_low, found.top_sharpe_ci95_high, found.top_deflated_sharpe, found.top_clears_checks], [best.id, best.text, best.holdout.sharpe, best.sharpe_ci95[0], best.sharpe_ci95[1], best.deflated_sharpe, best.clears_checks], 'the top candidate\'s numbers are also plain top-level fields an answer can cite');
  assert.ok(Object.keys(found).indexOf('top_holdout_sharpe') < Object.keys(found).indexOf('rules') && Object.keys(found).at(-2) === 'data', 'the headline numbers come first and the account of the data last');
  assert.ok(!('run' in best), 'the working arrays stay out of the result');
  assert.equal(typeof best.firing_today, 'boolean');
  assert.ok(Number.isFinite(found.buy_hold.holdout.sharpe));
  assert.deepEqual(found.signals, [{ name: 'SIG', series_id: 'rate:fixture:SIG:1d', units: 'USD', as_of: 1, rows: 700, content_hash: data('rate:fixture:SIG:1d').content_hash, revision: 'revised', point_in_time: 'no' }]);
  assert.match(found.note, /Candidates, not strategies\. \d+ rules were tried; thresholds came from training, rules were ranked on validation, and only the holdout columns are out-of-sample/);
  assert.match(found.note, /becomes a strategy only through a frozen spec the owner adopts; no tool can adopt one/);
  assert.match(found.note, /Not point-in-time: rate:fixture:SIG:1d/);
  assert.ok(JSON.stringify(found.model_card).length < 4500, `what the model is given of a search stays small (${JSON.stringify(found.model_card).length} bytes)`);
  assert.ok(JSON.stringify(found).length < 18000, `the whole result, cards and curves included, stays bounded (${JSON.stringify(found).length} bytes)`);
  assert.equal(JSON.stringify(await tool('series_rule_search')(args)), JSON.stringify(found), 'two runs are byte-identical');

  const back = await tool('series_backtest')({ asset: 'BTC', rule: best.rule });
  // What the model is given: a compact card whose numbers all fit in the 48 the chat lets an answer cite, headline figures included.
  { const citable = (tool, card) => createNumericReferences().add(tool, card).map(x => x.path), numbers = v => (typeof v === 'number' ? 1 : v && typeof v === 'object' ? Object.values(v).reduce((n, x) => n + numbers(x), 0) : 0);
    const seenBack = citable('series_backtest', back.model_card), seenSearch = citable('series_rule_search', found.model_card);
    for (const f of ['sharpe', 'buy_hold_sharpe', 'train_sharpe', 'validation_sharpe', 'holdout_sharpe', 'buy_hold_holdout_sharpe', 'deflated_sharpe', 'sharpe_ci95_low', 'sharpe_ci95_high', 'trades', 'holdout_trades', 'cagr_pct', 'max_drawdown_pct', 'random_entry_percentile']) assert.ok(seenBack.includes(f), `a backtest answer can cite ${f}`);
    assert.ok(numbers(back.model_card) <= 48, `${numbers(back.model_card)} numbers in the backtest card: every one is citable`);
    assert.deepEqual([back.model_card.sharpe, back.model_card.buy_hold_sharpe, back.model_card.holdout_sharpe, back.model_card.trades, back.model_card.text], [back.sharpe, back.buy_hold_sharpe, back.holdout_sharpe, back.trades, back.text], 'the card repeats the result, it does not recompute it');
    for (const f of ['trials', 'families', 'top_train_sharpe', 'top_validation_sharpe', 'top_holdout_sharpe', 'top_buy_hold_holdout_sharpe', 'top_deflated_sharpe', 'top_sharpe_ci95_low', 'top_sharpe_ci95_high', 'top_holdout_trades', 'top_holdout_return_per_year_pct']) assert.ok(seenSearch.includes(f), `a search answer can cite ${f}`);
    assert.ok(!JSON.stringify(found.model_card).includes('spark') && !('curve' in back.model_card), 'no chart points are sent to the model');
    assert.equal(found.model_card.rules.length, found.rules.length); }
  // Each shown candidate carries a small curve for its card: the whole period, starting at 1, with where the out-of-sample window begins.
  const spark = best.spark, firstTest = Date.parse(`${found.windows.test_from}T00:00:00Z`) / 1000;
  assert.deepEqual([spark.rule.length, spark.hold.length, spark.rule[0], spark.hold[0], spark.from, spark.to], [48, 48, 1, 1, traded[0].time, traded.at(-1).time]);
  near(spark.rule.at(-1), 1 + back.total_return_pct / 100, 1e-3); near(spark.hold.at(-1), 1 + back.buy_hold_return_pct / 100, 1e-3);
  assert.ok(spark.out_of_sample_from > 30 && spark.out_of_sample_from < 47, `the final fifth starts at point ${spark.out_of_sample_from}`);
  assert.ok(Math.abs((spark.from + (spark.to - spark.from) * spark.out_of_sample_from / 47) - firstTest) < 20 * DAY, 'that point sits at the start of the out-of-sample window');
  assert.ok(found.rules.every(r => r.spark.rule.length === 48 && r.spark.rule.every(Number.isFinite)));
  assert.deepEqual([back.kind, back.label, back.position, back.id], ['series_backtest', 'candidate', 'while_true', best.id], 'the backtest of a searched rule carries the same candidate id');
  const own = (await tool('series_rule_search')({ ...args, transforms: ['rsi', 'sma_diff'], top: 10 })).rules.find(r => r.rule.every(c => c.series === null));
  assert.ok(own, 'among ten families searched beside the signal, one is a rule on the traded series alone');
  assert.equal((await tool('series_backtest')({ asset: 'BTC', rule: own.rule })).id, own.id, 'a rule on the traded series alone has the same id whatever else was searched beside it');
  assert.ok(!('observed_at' in JSON.parse(JSON.stringify(found))) && !('observed_at' in JSON.parse(JSON.stringify(back))), 'a candidate result carries no clock');
  assert.deepEqual([back.kpis.holdout, back.kpis.validation, back.out_of_sample], [best.holdout, best.validation, 'holdout']);
  assert.deepEqual([back.holdout_sharpe, back.validation_sharpe, back.train_sharpe, back.sharpe_ci95_low, back.sharpe_ci95_high, back.holdout_trades], [back.kpis.holdout.sharpe, back.kpis.validation.sharpe, back.kpis.train.sharpe, back.sharpe_ci95[0], back.sharpe_ci95[1], back.kpis.holdout.trades]);
  assert.ok(Object.keys(back).indexOf('sharpe_ci95_low') < Object.keys(back).indexOf('kpis'), 'the numbers an answer quotes come before the detail');
  assert.deepEqual([back.trials, back.cumulative_trials, back.sharpe_ci95, back.random_entry_percentile], [found.trials + 1, found.trials + 1, best.sharpe_ci95, best.random_entry_percentile], 'the backtest is deflated for the search before it and itself; the interval and the random-entry percentile are the search\'s own, seeded by the candidate id');
  const counted = await tool('series_backtest')({ asset: 'BTC', rule: best.rule, trials: found.trials });
  assert.ok(counted.trials === counted.cumulative_trials && counted.trials > found.trials && counted.deflated_sharpe <= back.deflated_sharpe, 'a trial count passed in never lowers the count of every rule judged on the series');
  assert.match(back.note, /Deflated for \d+ rules tried \(\d+ judged on this series so far\)/);
  assert.ok(back.curve.length <= 250 && back.curve.every(p => Number.isFinite(p.equity) && Number.isFinite(p.buy_hold)));
  near(back.curve.at(-1).equity, 1 + back.total_return_pct / 100, 1e-4);
  assert.equal(back.firing_today, best.firing_today);
  assert.ok(Number.isFinite(back.sharpe) && Number.isFinite(back.buy_hold_sharpe) && Number.isFinite(back.average_hold_bars));
  assert.match(back.note, /A candidate, not a strategy/);
  const costly = await tool('series_backtest')({ asset: 'BTC', rule: best.rule, fee_bps: 50, slippage_bps: 50 });
  assert.ok(costly.total_return_pct < back.total_return_pct && costly.id !== back.id, 'higher costs lower the return and make another candidate');

  const old = await tool('series_backtest')({ asset: 'BTC', rule: [{ feature: 'rsi_14', op: '<=', value: 40 }] });
  assert.ok(old.hold === 5 && old.label === undefined && Array.isArray(old.recent_trades), 'a feature rule is backtested as before');
  const lift = await tool('series_rule_search')({ asset: 'BTC', objective: 'lift' });
  assert.ok(lift.label === undefined && Number.isFinite(lift.horizon) && lift.base, 'the hit-rate search is still there');
  await assert.rejects(tool('series_rule_search')({ asset: 'BTC', signals: ['NOPE'] }), /HTTP 404 for NOPE/);
  await assert.rejects(tool('series_rule_search')({ asset: 'BTC', signals: ['A', 'B', 'C', 'D', 'E'] }), /at most four other series/);
  await assert.rejects(tool('series_backtest')({ asset: 'BTC', rule: [{ transform: 'zscore', op: '>', value: 1 }], test_from: 'tomorrow' }), /not a date/);
  assert.ok(asked.some(a => a.series_id === undefined && a.asset === 'SIG'));
  const stored = await tool('series_rule_search')({ asset: 'BTC', signals: ['rate:fixture:SIG:1d'], transforms: ['zscore'], window: 20 }).catch(e => e);
  assert.ok(asked.some(a => a.series_id === 'rate:fixture:SIG:1d'), 'a stored series id is loaded by id');
  assert.ok(stored);
});

test('a candidate becomes a strategy only through a frozen spec the owner adopts, and no tool can adopt', async t => {
  const home = mkdtempSync(join(tmpdir(), 'finder-spec-')), db = new DatabaseSync(join(home, 'h.sqlite'));
  t.after(() => { db.close(); rmSync(home, { recursive: true, force: true }); });
  const { signal, closes } = planted(900), other = stamp(signal.map((close, i) => ({ time: START + i * DAY, close })), { publication: BAR, observation: 'point' });
  let seen = 700, clock = (START + 700 * DAY) * 1000;
  const data = id => ({ series_id: id, source: 'fixture', units: 'USD', as_of: 1, rows: seen, content_hash: 'c'.repeat(64), publication: BAR, revision: { behavior: 'final' }, point_in_time: { status: 'yes', note: '' } });
  const load = async a => (a.asset === 'SIG' ? { series_id: 'rate:fixture:SIG:1d', kind: 'rate', symbol: 'SIG', interval: '1d', source: 'fixture', rows: other.slice(0, seen), data: data('rate:fixture:SIG:1d') } : { series_id: 'crypto:fixture:BTC-USD:1d', kind: 'crypto', symbol: 'BTC-USD', interval: '1d', source: 'fixture', rows: bars(closes.slice(0, seen)), data: data('crypto:fixture:BTC-USD:1d') });
  const research = createSeriesResearch({ load, db, now: () => clock }), tool = name => research.tools().find(x => x.name === name).handler;
  const rule = [{ series: 'SIG', transform: 'zscore', window: 20, op: '>', value: 1 }];
  const frozen = await tool('freeze_hypothesis')({ statement: 'BTC rises after the signal z-score is above one', asset: 'BTC', rule, trials: 77 });
  assert.deepEqual([frozen.kind, frozen.spec, frozen.status, frozen.adopted], ['hypothesis', 'candidate', 'frozen candidate', false]);
  assert.match(frozen.candidate_id, /^cand_[0-9a-f]{16}$/);
  assert.deepEqual(Object.keys(frozen.in_sample), ['train', 'validation', 'holdout', 'deflated_sharpe', 'sharpe_ci95', 'random_entry_percentile', 'clears_checks', 'trials']);
  assert.equal(frozen.in_sample.trials, 77);
  assert.match(frozen.note, /still a candidate.*no tool can adopt one.*adopt-spec\.mjs/s);
  assert.equal((await tool('grade_hypothesis')({ id: frozen.id })).status, 'pending', 'nothing after the freeze yet');
  seen = 900; clock = (START + 900 * DAY) * 1000;
  const graded = await tool('grade_hypothesis')({ id: frozen.id });
  assert.deepEqual([graded.kind, graded.spec, graded.status, graded.adopted, graded.out_of_sample.bars], ['hypothesis_grade', 'candidate', 'graded', false, 200], 'only the 200 bars after the freeze are graded');
  assert.ok(graded.out_of_sample.trades >= 3 && Number.isFinite(graded.out_of_sample.sharpe) && Number.isFinite(graded.buy_hold.sharpe));
  assert.deepEqual(graded.in_sample, frozen.in_sample, 'the numbers seen at the freeze do not change');
  assert.match(graded.note, /Still a candidate/);
  // No tool adopts: none is named for it and none writes the field.
  assert.ok(!research.tools().some(x => /adopt/i.test(x.name)), 'no tool is named for adoption');
  for (const x of research.tools().filter(x => ['list_hypotheses', 'grade_hypothesis', 'freeze_hypothesis'].includes(x.name))) await x.handler(x.name === 'freeze_hypothesis' ? { statement: 'another frozen candidate spec', asset: 'BTC', rule } : { id: frozen.id });
  assert.equal(db.prepare('SELECT COUNT(*) n FROM hypotheses WHERE adopted_at IS NOT NULL').get().n, 0, 'after every tool has run, nothing is adopted');
  assert.deepEqual((await tool('list_hypotheses')({})).hypotheses.map(h => h.status), ['frozen candidate', 'frozen candidate']);
  // The owner's command, with the owner's SSH signature over the spec hash (series/check-order.mjs verifies it).
  const SIGNED = '-----BEGIN SSH SIGNATURE-----\nfixture\n-----END SSH SIGNATURE-----\n';
  assert.equal(candidateSpecs(db).length, 2);
  assert.throws(() => adoptSpec(db, frozen.id, 'not a signature', () => clock), /needs an SSH signature/);
  const ungraded = candidateSpecs(db).find(h => h.id !== frozen.id);
  assert.throws(() => adoptSpec(db, ungraded.id, SIGNED, () => clock), /no grade other than pending/, 'a candidate never graded is not adopted');
  const adopted = adoptSpec(db, frozen.id, SIGNED, () => clock);
  assert.equal(adopted.adopted_at, new Date(clock).toISOString());
  assert.throws(() => adoptSpec(db, frozen.id, SIGNED), /already adopted/);
  assert.throws(() => adoptSpec(db, 'missing', SIGNED), /No frozen spec/);
  const plain = await tool('freeze_hypothesis')({ statement: 'An older hit-rate hypothesis', asset: 'BTC', rule: [{ feature: 'rsi_14', op: '<=', value: 30 }] });
  assert.throws(() => adoptSpec(db, plain.id, SIGNED), /hit-rate hypothesis, not a candidate spec/);
  const listed = (await tool('list_hypotheses')({})).hypotheses.find(h => h.id === frozen.id);
  assert.deepEqual([listed.status, listed.spec, listed.candidate_id], ['adopted strategy', 'candidate', frozen.candidate_id]);
  assert.match((await tool('grade_hypothesis')({ id: frozen.id })).note, /Adopted by the owner/);
});

test('a condition can say how change is measured, and a rule that does not say keeps its text and its id', () => {
  // A yield that halves while its daily moves stay the same size: the same moves are twice as large relative to it.
  const n = 90, level = Array.from({ length: n }, (_, i) => (i < 45 ? 4 : 2) + (i % 2 ? 0.04 : 0)), traded = bars(Array.from({ length: n }, (_, i) => 100 + i));
  const rate = { name: 'YIELD', rows: bars(level), level: true }, frame = createFrame({ name: null, rows: traded, level: false }, [rate]);
  const plain = checkConditions([{ series: 'YIELD', transform: 'volatility', window: 20, op: '>', value: 1.5 }]), relative = checkConditions([{ series: 'YIELD', transform: 'volatility', window: 20, changes: 'percent', op: '>', value: 1.5 }]);
  near(frame.column(plain[0])[30], frame.column(plain[0])[80], 1e-9);
  assert.ok(frame.column(plain[0])[80] < 0.05, 'a rate read by plain differences moves 0.04 a bar whatever its level');
  near(frame.column(relative[0])[30], transform(level, 'volatility', { window: 20, level: false })[30]);
  assert.ok(frame.column(relative[0])[30] < 1.5 && frame.column(relative[0])[80] > 1.5, 'read by percent changes, the same moves are larger against the lower level');
  assert.deepEqual([frame.signal(plain)[80], frame.signal(relative)[80]], [false, true], 'so the two readings of one threshold disagree');
  assert.equal(describeConditions(plain, 'T'), 'volatility(YIELD, 20) > 1.5');
  assert.equal(describeConditions(relative, 'T'), 'volatility(YIELD, 20, percent changes) > 1.5');
  const id = conditions => candidateId({ conditions, traded: 'crypto:x:T:1d', costs: checkCosts({}), hashes: ['a'] });
  assert.equal(plain[0].changes, undefined, 'nothing is added to a rule that did not ask');
  assert.equal(id(plain), id([{ series: 'YIELD', transform: 'volatility', window: 20, op: '>', value: 1.5 }]), 'and its id is the one it had before the option existed');
  assert.notEqual(id(plain), id(relative), 'a rule that asks is a different candidate');
  const price = createFrame({ name: null, rows: traded, level: false }, [{ name: 'P', rows: bars(level), level: false }]);
  near(price.column(checkConditions([{ series: 'P', transform: 'volatility', window: 20, changes: 'difference', op: '>', value: 0 }])[0])[80], frame.column(plain[0])[80]);
  assert.throws(() => checkConditions([{ transform: 'volatility', changes: 'log', op: '>', value: 1 }]), /changes must be one of percent, difference/);
  assert.throws(() => checkConditions([{ transform: 'zscore', changes: 'percent', op: '>', value: 1 }]), /changes applies to volatility, rsi, sma_diff/);
});
