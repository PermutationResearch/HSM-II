// The guardrail statistics: the deflated Sharpe reproduces the worked example of the paper it comes from, more trials
// always deflate more, the bootstrap interval and the random-entry percentile are reproducible from a seed and say
// what they should on series built to be lucky or skilful, and near-duplicate rules fold into one family.
import test from 'node:test';
import assert from 'node:assert/strict';
import { bootstrapSharpe, deflatedFrom, deflatedSharpe, expectedMaxSharpe, families, holds, moments, normalCdf, normalInverse, positionCorrelation, randomEntry, seedOf, seeded } from '../series/guardrails.mjs';

const near = (a, b, eps) => assert.ok(Math.abs(a - b) <= eps, `${a} is not ${b} within ${eps}`);
// Approximately normal draws from a seeded generator (the sum of twelve uniforms, minus six).
const normals = (n, seed, mean = 0, sd = 1) => { const r = seeded(seed); return Array.from({ length: n }, () => { let s = 0; for (let k = 0; k < 12; k += 1) s += r(); return mean + sd * (s - 6); }); };

test('the normal distribution and its inverse', () => {
  near(normalCdf(0), 0.5, 1e-7); near(normalCdf(1.959964), 0.975, 1e-6); near(normalCdf(-1.281552), 0.1, 1e-6); near(normalCdf(3), 0.998650, 1e-6);
  near(normalInverse(0.975), 1.959964, 1e-6); near(normalInverse(0.5), 0, 1e-9); near(normalInverse(0.001), -3.090232, 1e-6);
  for (const p of [0.0001, 0.01, 0.2, 0.5, 0.9, 0.9999]) near(normalCdf(normalInverse(p)), p, 2e-7);
  assert.throws(() => normalInverse(1), /strictly between 0 and 1/);
});

test('the seeded generator repeats itself and a seed comes from a candidate id', () => {
  const a = seeded(42), b = seeded(42), c = seeded(43), first = [a(), a(), a()];
  assert.deepEqual(first, [b(), b(), b()]);
  assert.notDeepEqual(first, [c(), c(), c()]);
  assert.ok(first.every(x => x >= 0 && x < 1));
  assert.equal(seedOf('cand_0123456789abcdef'), seedOf('cand_0123456789abcdef'));
  assert.notEqual(seedOf('cand_0123456789abcdef'), seedOf('cand_0123456789abcdee'));
});

test('moments: per-bar Sharpe, skewness and kurtosis', () => {
  const m = moments([0.01, 0.03, -0.02, 0.02, 0.01]);
  near(m.sharpe, 0.01 / Math.sqrt((0 + 0.0004 + 0.0009 + 0.0001 + 0) / 4), 1e-12);
  near(moments(normals(20000, 7)).skew, 0, 0.06); near(moments(normals(20000, 7)).kurtosis, 2.9, 0.1);
  assert.equal(moments([1, 1, 1, 1]), null, 'no variation, no Sharpe');
  assert.equal(moments([1, 2]), null);
});

test('the deflated Sharpe reproduces the worked example of Bailey and López de Prado (2014)', () => {
  // An annualized Sharpe of 2.5 over 1250 daily returns with skewness -3 and kurtosis 10, the best of 100 trials whose
  // annualized Sharpes had variance 1/2: the paper gives an expected maximum of 0.1132 per day and a DSR of 0.9004.
  const example = { sharpe: 2.5 / Math.sqrt(250), n: 1250, skew: -3, kurtosis: 10, trials: 100, variance: 0.5 / 250 };
  near(expectedMaxSharpe(example), 0.1132, 0.0003);
  near(deflatedFrom(example).value, 0.9004, 0.002);
  near(deflatedFrom({ ...example, trials: 1 }).value, normalCdf(example.sharpe * Math.sqrt(1249) / Math.sqrt(1 + 3 * example.sharpe + 2.25 * example.sharpe ** 2)), 1e-12);
  assert.equal(expectedMaxSharpe({ trials: 1, variance: 1, n: 100 }), 0, 'one trial has nothing to deflate');
  near(expectedMaxSharpe({ trials: 50, variance: null, n: 401 }), expectedMaxSharpe({ trials: 50, variance: 1 / 400, n: 401 }), 1e-15);
});

test('more trials deflate more, and noise does not look like skill once they are counted', () => {
  const lucky = normals(500, 11, 0.0012, 0.01), values = [1, 10, 100, 1000, 100000].map(trials => deflatedSharpe(lucky, { trials }).value);
  assert.ok(values.every((v, i) => !i || v < values[i - 1]), `strictly falling with the trial count: ${values.map(v => v.toFixed(3))}`);
  assert.ok(values[0] > 0.95 && values.at(-1) < 0.5, 'convincing as a single test, unconvincing as the best of a hundred thousand');
  const skilful = normals(1500, 12, 0.004, 0.01);
  assert.ok(deflatedSharpe(skilful, { trials: 1000 }).value > 0.99);
  assert.equal(deflatedSharpe([0, 0, 0, 0]), null);
});

test('the bootstrap interval is reproducible, brackets the Sharpe, and narrows with more bars', () => {
  const short = normals(250, 3, 0.001, 0.01), long = normals(4000, 3, 0.001, 0.01), annual = xs => moments(xs).sharpe * Math.sqrt(365);
  const a = bootstrapSharpe(short, { perYear: 365, random: seeded(5) }), again = bootstrapSharpe(short, { perYear: 365, random: seeded(5) }), other = bootstrapSharpe(short, { perYear: 365, random: seeded(6) }), b = bootstrapSharpe(long, { perYear: 365, random: seeded(5) });
  assert.deepEqual(a, again, 'the same seed gives the same interval');
  assert.notDeepEqual(a, other);
  assert.ok(a.low < annual(short) && annual(short) < a.high && b.low < annual(long) && annual(long) < b.high);
  assert.ok(b.high - b.low < (a.high - a.low) / 2, 'sixteen times the bars, an interval less than half as wide');
  assert.deepEqual([a.resamples, a.block], [1000, 6], 'blocks of about the cube root of the bars');
  assert.equal(bootstrapSharpe(short.slice(0, 10), { perYear: 365, random: seeded(1) }), null, 'too few bars for an interval');
});

test('random entries: good timing beats almost all of them, bad timing almost none, and holds are kept', () => {
  const moves = normals(400, 21, 0, 0.01), best = moves.map((m, i) => (m > 0.006 && i > 0 && i < 399 ? 1 : 0)), worst = moves.map((m, i) => (m < -0.006 && i > 0 && i < 399 ? 1 : 0));
  const run = pos => { const r = pos.map((p, i) => p * moves[i]); return randomEntry(pos, moves, { sharpe: moments(r).sharpe, random: seeded(9) }); };
  const good = run(best), bad = run(worst);
  assert.ok(good.percentile > 0.99 && bad.percentile < 0.01, `good ${good.percentile}, bad ${bad.percentile}`);
  assert.deepEqual(run(best), good, 'the same seed gives the same percentile');
  assert.equal(good.blocks, holds(best).length);
  assert.deepEqual(holds([0, 1, 1, 0, 1, 0, 0, 1, 1, 1]), [2, 1, 3]);
  assert.equal(randomEntry(new Array(50).fill(1), moves.slice(0, 50), { sharpe: 0.1, random: seeded(1) }), null, 'always in the market: there is no timing to judge');
  assert.equal(randomEntry(new Array(50).fill(0), moves.slice(0, 50), { sharpe: 0.1, random: seeded(1) }), null);
  // Costs are charged to the random strategies too: with a cost per change, a rule that trades often is compared with others that trade as often.
  const costly = randomEntry(best, moves, { sharpe: moments(best.map((p, i) => p * moves[i])).sharpe, perChange: 0.002, random: seeded(9) });
  assert.ok(costly.percentile >= good.percentile - 1e-9);
});

test('near-duplicate rules fold into one family; different ideas stay apart', () => {
  const a = [0, 1, 1, 0, 0, 1, 0, 0, 1, 1], almost = [0, 1, 1, 0, 0, 1, 0, 0, 1, 0], other = [1, 0, 0, 1, 1, 0, 1, 0, 0, 0], unrelated = [0, 0, 1, 1, 0, 0, 0, 1, 0, 1];
  assert.equal(positionCorrelation(a, a), 1);
  assert.ok(positionCorrelation(a, almost) > 0.8 && positionCorrelation(a, other) < 0);
  assert.equal(positionCorrelation([1, 1, 1], [1, 1, 1]), 1);
  assert.equal(positionCorrelation([1, 1, 1], [0, 1, 0]), 0);
  const item = (name, positions, key = name, values = [1], spreads = [1]) => ({ name, positions, key, values, spreads });
  const byPosition = families([item('first', a), item('copy', a, 'another key'), item('opposite', other), item('unrelated', unrelated)]);
  assert.deepEqual(byPosition.map(f => f.members.map(m => m.name)), [['first', 'copy'], ['opposite'], ['unrelated']], 'the same positions under another name are one family, led by the better-ranked rule');
  const byThreshold = families([item('z > 1.00', a, 'S|zscore|30|>', [1.0], [2]), item('z > 1.15', unrelated, 'S|zscore|30|>', [1.15], [2]), item('z > 1.50', other, 'S|zscore|30|>', [1.5], [2])]);
  assert.deepEqual(byThreshold.map(f => f.members.length), [2, 1], 'the same transform of the same series with a threshold within a tenth of its spread is the same rule');
});
