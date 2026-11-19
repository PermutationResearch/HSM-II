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
import { FINDER_VERSION, TRANSFORMS, buyAndHold, candidateId, checkConditions, checkCosts, createFrame, curve, describeConditions, kpis, returns, search, transform, windows } from '../series/finder.mjs';
import { stamp } from '../series/point-in-time.mjs';
import { createSeriesResearch } from '../series/series-research.mjs';

const DAY = 86400, START = Date.UTC(2023, 0, 2) / 1000, BAR = { rule: 'period_end', lag_seconds: 0 };
const noise = i => ((i * 7919 + 13) % 101) / 101 - 0.5;                       // deterministic, in [-0.5, 0.5)
const bars = closes => stamp(closes.map((close, i) => ({ time: START + i * DAY, close })), { publication: BAR, observation: 'bar' });
const near = (a, b, eps = 1e-9) => assert.ok(Math.abs(a - b) <= eps, `${a} is not ${b}`);
// A signal series and a traded series that rises 1.2% over the interval two bars after the signal's 20-bar z-score
// was above 1 (one bar to act, one bar held), and drifts down on noise otherwise.
function planted(n = 700) {
  const signal = Array.from({ length: n }, (_, i) => 50 + 8 * Math.sin(i / 9) + 6 * noise(i * 3)), z = transform(signal, 'zscore', { window: 20, level: true }), closes = [100];
  for (let j = 0; j < n - 1; j += 1) closes.push(closes[j] * (1 + (j >= 1 && z[j - 1] > 1 ? 0.012 : 0.004 * noise(j * 5) - 0.001)));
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
  assert.equal(curve(bars(Array.from({ length: 2000 }, (_, i) => 100 + i)), new Array(1999).fill(0), Array.from({ length: 1999 }, (_, i) => i)).length, 400, 'a long curve is thinned, first and last kept');
});

test('the test window is the last share of bars or a date range; training can start late and skip ranges', () => {
  const rows = bars(Array.from({ length: 501 }, (_, i) => 100 + i)), day = i => new Date((START + i * DAY) * 1000).toISOString().slice(0, 10);
  const plain = windows(rows);
  assert.deepEqual([plain.train.length, plain.test.length, plain.train.at(-1), plain.test[0]], [400, 100, 399, 400]);
  assert.match(plain.described.rule, /last 20% of bars/);
  const dated = windows(rows, { test_from: day(300), test_to: day(349), train_from: day(100), exclude: [{ from: day(150), to: day(159) }] });
  assert.deepEqual([dated.test[0], dated.test.at(-1), dated.train[0], dated.train.length], [300, 349, 100, 190], 'bars after the test window never train');
  assert.ok(!dated.train.some(i => i >= 150 && i <= 159));
  assert.deepEqual(dated.described.excluded, [{ from: day(150), to: day(159) }]);
  assert.throws(() => windows(rows, { holdout_pct: 80 }), /holdout_pct/);
  assert.throws(() => windows(rows, { test_from: 'soon' }), /not a date/);
  assert.throws(() => windows(rows, { test_from: day(495) }), /needs at least 40 and 10/);
  assert.throws(() => windows(bars([1, 2, 3])), /at least 61/);
});

test('the search finds a planted rule, counts every rule it judged, and never looks at the test window', () => {
  const { signal, closes } = planted(), traded = bars(closes), other = stamp(signal.map((close, i) => ({ time: START + i * DAY, close })), { publication: BAR, observation: 'point' });
  const frame = () => createFrame({ name: null, rows: traded }, [{ name: 'SIG', rows: other, level: true }]), costs = checkCosts({}), split = windows(traded);
  const options = { series: [null, 'SIG'], transforms: ['zscore', 'percentile'], window: 20, costs, split };
  const found = search(frame(), options), top = found.candidates[0];
  assert.equal(found.trials, found.singles + found.pairs);
  assert.equal(found.singles, 2 * 2 * 6, 'two series, two transforms, six thresholds each');
  assert.ok(found.pairs > 0 && found.eligible <= found.trials);
  assert.equal(top.conditions[0].series, 'SIG');
  assert.ok(top.train.sharpe > 3 && top.test.sharpe > 3, `the planted rule holds on the window the search never saw (train ${top.train.sharpe}, test ${top.test.sharpe})`);
  assert.ok(top.test.sharpe > buyAndHold(traded, found.used.test).sharpe);
  assert.equal(JSON.stringify(search(frame(), options)), JSON.stringify(found), 'the same rows give the same bytes');
  // Scramble every close in the test window: the rules chosen and their training numbers must not move.
  const cut = split.test[0], scrambled = bars(closes.map((c, i) => (i > cut ? c * (1 + 0.3 * noise(i)) : c)));
  const again = search(createFrame({ name: null, rows: scrambled }, [{ name: 'SIG', rows: other, level: true }]), { ...options, series: ['SIG'], split: windows(scrambled) }), before = search(frame(), { ...options, series: ['SIG'] });
  assert.deepEqual(again.candidates.map(c => [c.conditions, c.train]), before.candidates.map(c => [c.conditions, c.train]), 'test-window prices change neither the rules nor their training numbers');
  assert.notDeepEqual(again.candidates.map(c => c.test), before.candidates.map(c => c.test));
  assert.equal(search(frame(), { ...options, objective: 'total_return' }).candidates[0].conditions[0].series, 'SIG');
  assert.throws(() => search(frame(), { ...options, objective: 'lift' }), /objective must be one of/);
});

test('cleaning is explicit: drop judges only bars where every searched series has a value, keep uses them all', () => {
  const { signal, closes } = planted(), traded = bars(closes), late = stamp(signal.map((close, i) => ({ time: START + i * DAY, close })).slice(300), { publication: BAR, observation: 'point' });
  const frame = () => createFrame({ name: null, rows: traded }, [{ name: 'SIG', rows: late, level: true }]), options = { series: [null, 'SIG'], transforms: ['zscore'], window: 20, costs: checkCosts({}), split: windows(traded) };
  const dropped = search(frame(), options), kept = search(frame(), { ...options, cleaning: 'keep' });
  assert.equal(dropped.cleaning, 'drop');
  assert.ok(dropped.dropped_bars >= 319, `${dropped.dropped_bars} bars before the other series had a full window were left out`);
  assert.equal(dropped.used.train.length + dropped.used.test.length + dropped.dropped_bars, 699);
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
  assert.equal(found.windows.train_bars + found.windows.test_bars, 699);
  assert.ok(found.rules.length >= 1 && found.rules.length <= 5);
  const best = found.rules[0];
  assert.match(best.id, /^cand_[0-9a-f]{16}$/);
  for (const part of [best.train, best.holdout]) assert.deepEqual(Object.keys(part), ['bars', 'total_return_pct', 'return_per_year_pct', 'sharpe', 'max_drawdown_pct', 'trades', 'hit_rate', 'average_hold_bars', 'pct_time_active']);
  assert.equal(typeof best.firing_today, 'boolean');
  assert.ok(Number.isFinite(found.buy_hold.holdout.sharpe));
  assert.deepEqual(found.signals, [{ name: 'SIG', series_id: 'rate:fixture:SIG:1d', units: 'USD', as_of: 1, rows: 700, content_hash: data('rate:fixture:SIG:1d').content_hash, revision: 'revised', point_in_time: 'no' }]);
  assert.match(found.note, /Candidates, not strategies: \d+ rules were tried/);
  assert.match(found.note, /Not point-in-time: rate:fixture:SIG:1d/);
  assert.ok(JSON.stringify(found).length < 9000, `a search result stays small (${JSON.stringify(found).length} bytes)`);
  assert.equal(JSON.stringify(await tool('series_rule_search')(args)), JSON.stringify(found), 'two runs are byte-identical');

  const back = await tool('series_backtest')({ asset: 'BTC', rule: best.rule });
  assert.deepEqual([back.kind, back.label, back.position, back.id], ['series_backtest', 'candidate', 'while_true', best.id], 'the backtest of a searched rule carries the same candidate id');
  const own = (await tool('series_rule_search')({ ...args, transforms: ['rsi'] })).rules.find(r => r.rule.every(c => c.series === null));
  assert.equal((await tool('series_backtest')({ asset: 'BTC', rule: own.rule })).id, own.id, 'a rule on the traded series alone has the same id whatever else was searched beside it');
  assert.ok(!('observed_at' in JSON.parse(JSON.stringify(found))) && !('observed_at' in JSON.parse(JSON.stringify(back))), 'a candidate result carries no clock');
  assert.deepEqual(back.kpis.holdout, best.holdout);
  assert.ok(back.curve.length <= 400 && back.curve.every(p => Number.isFinite(p.equity) && Number.isFinite(p.buy_hold)));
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
