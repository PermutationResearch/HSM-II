// The candidate finder (2026-11-18): rules of one or two conditions joined by AND, each a transform of any catalog
// series compared with a threshold, searched on a training window and reported on a window the search never saw.
// Everything here is arithmetic on rows the series desk already stamped; nothing reads a source or a clock.
//
// What a result is: a CANDIDATE. Thresholds come from a training window, rules are ranked on a validation window, and
// a final window that nothing here chooses from is reported as out-of-sample. A candidate was still the best of
// `trials` rules, so guardrails.mjs says how much of its Sharpe luck alone would explain. A candidate becomes a
// strategy only through a frozen spec the owner adopts (series-research.mjs); nothing here can do that.
//
// Timing. A condition is judged at the end of each bar of the traded series from the latest value of its series that
// was public by then (alignAsOf on available_at, never a join by date). The position it asks for is taken one bar
// later: a signal at the end of bar i is held from the close of bar i+1. Costs are charged on every change of
// position.
import { createHash } from 'node:crypto';
import { round } from '../core/lifecycle.mjs';
import { alignAsOf } from './point-in-time.mjs';
import { bootstrapSharpe, deflatedSharpe, families, moments, randomEntry, seeded } from './guardrails.mjs';

/** Changes when the arithmetic changes, so an old candidate id cannot be mistaken for a new result. */
export const FINDER_VERSION = 'finder-2';
export const TRANSFORMS = Object.freeze({
  zscore: 'value minus its mean over the window, in standard deviations of the window',
  rsi: 'RSI over the window: gains over gains plus losses of the bar-to-bar changes, 0 to 100',
  volatility: 'standard deviation of bar-to-bar changes over the window (percent changes for a price, plain differences for a rate or level)',
  sma: 'mean of the window, in the series\' own units',
  sma_diff: 'fast mean against slow mean (7 against the window by default): percent for a price, plain difference for a rate or level',
  percentile: 'where the value ranks within the window, 0 to 100',
});
export const OBJECTIVES = Object.freeze(['sharpe', 'total_return']);
const DAY = 86400, YEAR = 365.25 * DAY;
const mean = xs => xs.reduce((a, b) => a + b, 0) / xs.length;
const stdev = xs => { if (xs.length < 2) return null; const m = mean(xs); return Math.sqrt(xs.reduce((a, x) => a + (x - m) ** 2, 0) / (xs.length - 1)); };

/**
 * One transform of a series of values, oldest first. The value at i uses values up to i only; it is null until the
 * window is full or when the window holds a missing value. `level` is true for a rate or level that can be zero or
 * negative, where percent changes mean nothing.
 */
export function transform(values, name, { window = 30, fast = 7, level = false } = {}) {
  const n = values.length, out = new Array(n).fill(null), w = Math.floor(window);
  if (!(name in TRANSFORMS)) throw new Error(`transform must be one of ${Object.keys(TRANSFORMS).join(', ')}`);
  if (!Number.isInteger(w) || w < 2 || w > 1000) throw new Error('window must be a whole number of bars from 2 to 1000');
  const full = (from, to) => { for (let k = from; k <= to; k += 1) if (!Number.isFinite(values[k])) return false; return from >= 0; };
  const change = k => (level ? values[k] - values[k - 1] : values[k - 1] ? (values[k] / values[k - 1] - 1) * 100 : null);
  for (let i = 0; i < n; i += 1) {
    if (name === 'zscore') { if (!full(i - w + 1, i)) continue; const win = values.slice(i - w + 1, i + 1), sd = stdev(win); out[i] = sd ? (values[i] - mean(win)) / sd : null; }
    else if (name === 'sma') { if (full(i - w + 1, i)) out[i] = mean(values.slice(i - w + 1, i + 1)); }
    else if (name === 'sma_diff') {
      const f = Math.floor(fast);
      if (!Number.isInteger(f) || f < 1 || f >= w) throw new Error('fast must be a whole number of bars below the window');
      if (!full(i - w + 1, i)) continue;
      const slow = mean(values.slice(i - w + 1, i + 1)), quick = mean(values.slice(i - f + 1, i + 1));
      out[i] = level ? quick - slow : slow ? (quick / slow - 1) * 100 : null;
    }
    else if (name === 'percentile') { if (!full(i - w + 1, i)) continue; let below = 0; for (let k = i - w + 1; k <= i; k += 1) if (values[k] <= values[i]) below += 1; out[i] = below / w * 100; }
    else {
      if (!full(i - w, i)) continue;
      const changes = []; for (let k = i - w + 1; k <= i; k += 1) changes.push(change(k));
      if (changes.some(c => !Number.isFinite(c))) continue;
      if (name === 'volatility') out[i] = stdev(changes);
      else { let up = 0, down = 0; for (const c of changes) { if (c > 0) up += c; else down -= c; } out[i] = up + down ? 100 * up / (up + down) : 50; }
    }
  }
  return out;
}

/** How a condition may measure bar-to-bar changes, overriding the series' own kind (percent for a price, difference for a rate). */
export const CHANGES = Object.freeze(['percent', 'difference']);
const USES_CHANGES = ['volatility', 'rsi', 'sma_diff'];

/** A condition as written by a caller, checked and given its defaults. `series` is null for the traded series. */
export function checkCondition(c) {
  if (!c || typeof c !== 'object') throw new Error('a condition is an object: { series, transform, window, op, value }');
  if (!(c.transform in TRANSFORMS)) throw new Error(`transform must be one of ${Object.keys(TRANSFORMS).join(', ')}`);
  if (!['<=', '>'].includes(c.op)) throw new Error('op must be <= or >');
  if (!Number.isFinite(c.value)) throw new Error('value must be a finite number');
  const window = c.window === undefined ? 30 : Math.floor(c.window), out = { series: c.series ? String(c.series).trim() : null, transform: c.transform, window, op: c.op, value: c.value };
  if (!Number.isInteger(window) || window < 2 || window > 1000) throw new Error('window must be a whole number of bars from 2 to 1000');
  if (c.transform === 'sma_diff') { out.fast = c.fast === undefined ? Math.min(7, window - 1) : Math.floor(c.fast); if (!Number.isInteger(out.fast) || out.fast < 1 || out.fast >= window) throw new Error('fast must be a whole number of bars below the window'); }
  // Set only when asked for, so a rule written without it keeps its text and its candidate id.
  if (c.changes !== undefined && c.changes !== null) {
    if (!CHANGES.includes(c.changes)) throw new Error(`changes must be one of ${CHANGES.join(', ')}`);
    if (!USES_CHANGES.includes(c.transform)) throw new Error(`changes applies to ${USES_CHANGES.join(', ')}; ${c.transform} reads the values themselves`);
    out.changes = c.changes;
  }
  return out;
}
export function checkConditions(rule) {
  const list = Array.isArray(rule) ? rule : rule?.conditions;
  if (!Array.isArray(list) || list.length < 1 || list.length > 2) throw new Error('a rule has one or two conditions');
  return list.map(checkCondition);
}
const describeOne = (c, traded) => `${c.transform}(${c.series ?? traded}, ${c.transform === 'sma_diff' ? `${c.fast} vs ${c.window}` : c.window}${c.changes ? `, ${c.changes} changes` : ''}) ${c.op} ${round(c.value, 4)}`;
export const describeConditions = (conds, traded = 'traded series') => conds.map(c => describeOne(c, traded)).join(' AND ');
const columnKey = c => `${c.series ?? ''}|${c.transform}|${c.window}|${c.fast ?? ''}|${c.changes ?? ''}`;

/**
 * The traded bars with every transform a rule may ask for, each read as of the bar's end.
 * `traded` and each of `others` are { name, rows (stamped, oldest first), level }.
 */
export function createFrame(traded, others = []) {
  const bars = traded.rows, decide = bars.map(r => (Number.isFinite(r.available_at) ? r.available_at : r.time)), byName = new Map([[null, traded], ...others.map(o => [o.name, o])]), columns = new Map();
  function column(c) {
    const key = columnKey(c);
    if (columns.has(key)) return columns.get(key);
    const source = byName.get(c.series ?? null);
    if (!source) throw new Error(`no series ${c.series} was loaded for this search`);
    const values = transform(source.rows.map(r => r.close), c.transform, { window: c.window, fast: c.fast, level: c.changes ? c.changes === 'difference' : source.level });
    // A value older than five of its series' own steps (and five days) is stale, not current.
    const steps = source.rows.slice(1).map((r, i) => r.time - source.rows[i].time).sort((a, b) => a - b), stale = Math.max(5 * (steps[Math.floor(steps.length / 2)] ?? DAY), 5 * DAY);
    const stamped = source.rows.map((r, k) => ({ available_at: Number.isFinite(r.available_at) ? r.available_at : r.time, value: values[k] }));
    const joined = alignAsOf(decide, stamped).map((r, i) => (r && Number.isFinite(r.value) && decide[i] - r.available_at <= stale ? r.value : null));
    columns.set(key, joined);
    return joined;
  }
  return { bars, column, signal: conds => { const cols = conds.map(column); return bars.map((_, i) => { let all = true; for (let k = 0; k < conds.length; k += 1) { const v = cols[k][i]; if (v === null) return null; if (!(conds[k].op === '<=' ? v <= conds[k].value : v > conds[k].value)) all = false; } return all; }); } };
}

const iso = t => new Date(t * 1000).toISOString().slice(0, 10);
const dateOf = value => { if (value === undefined || value === null) return null; const t = typeof value === 'number' ? value : Date.parse(`${value}T00:00:00Z`) / 1000; if (!Number.isFinite(t)) throw new Error(`"${value}" is not a date; write YYYY-MM-DD`); return t; };

/**
 * Three windows of intervals (bar i to bar i+1). The final window is the last `holdout_pct` percent, or
 * `test_from`..`test_to` by date: nothing that chooses a rule ever reads it. The validation window is the
 * `validation_pct` percent of bars just before it: rules are ranked there. Training is everything earlier, from
 * `train_from` on, without the `exclude` ranges: thresholds come from it.
 */
export function windows(bars, { holdout_pct = 20, validation_pct = 20, test_from, test_to, train_from, exclude = [] } = {}) {
  const n = bars.length - 1;
  if (n < 100) throw new Error(`only ${bars.length} bars; a search needs at least 101`);
  if (!(holdout_pct >= 5 && holdout_pct <= 50)) throw new Error('holdout_pct must be from 5 to 50');
  if (!(validation_pct >= 5 && validation_pct <= 40)) throw new Error('validation_pct must be from 5 to 40');
  const from = dateOf(test_from), to = dateOf(test_to), start = dateOf(train_from), holes = (exclude || []).map(r => [dateOf(r.from), dateOf(r.to)]);
  if (holes.some(([a, b]) => a === null || b === null || b < a)) throw new Error('each exclude range needs from and to dates, in order');
  const testStart = from ?? bars[Math.floor(n * (1 - holdout_pct / 100))].time, testEnd = to ?? Infinity, train = [], validation = [], test = [];
  if (testEnd < testStart) throw new Error('test_to is before test_from');
  let firstTest = 0; while (firstTest < n && bars[firstTest].time < testStart) firstTest += 1;
  const validationStart = bars[Math.max(0, firstTest - Math.floor(n * validation_pct / 100))].time;
  for (let i = 0; i < n; i += 1) {
    const t = bars[i].time;
    if (t >= testStart && t <= testEnd) test.push(i);
    else if (t >= validationStart && t < testStart) validation.push(i);
    else if (t < validationStart && (start === null || t >= start) && !holes.some(([a, b]) => t >= a && t <= b + DAY - 1)) train.push(i);
  }
  if (train.length < 40 || validation.length < 20 || test.length < 20) throw new Error(`the split leaves ${train.length} training, ${validation.length} validation and ${test.length} final bars; it needs at least 40, 20 and 20`);
  const span = (name, set) => ({ [`${name}_from`]: iso(bars[set[0]].time), [`${name}_to`]: iso(bars[set.at(-1)].time), [`${name}_bars`]: set.length });
  return { train, validation, test, described: { ...span('train', train), ...span('validation', validation), ...span('test', test), excluded: holes.map(([a, b]) => ({ from: iso(a), to: iso(b) })),
    rule: `thresholds come from training, rules are ranked on validation, and the final window (${from === null ? `the last ${holdout_pct}% of bars` : 'set by date'}) is only reported` } };
}

export function checkCosts({ fee_bps = 10, slippage_bps = 5, funding_bps_per_day = 0, borrow_bps_per_year = 0, side = 'long' } = {}) {
  for (const [name, v, max] of [['fee_bps', fee_bps, 200], ['slippage_bps', slippage_bps, 200], ['funding_bps_per_day', funding_bps_per_day, 100], ['borrow_bps_per_year', borrow_bps_per_year, 5000]]) if (!Number.isFinite(v) || Math.abs(v) > max || (name !== 'funding_bps_per_day' && v < 0)) throw new Error(`${name} must be a number from 0 to ${max}`);
  if (!['long', 'short'].includes(side)) throw new Error('side must be long or short');
  return { fee_bps, slippage_bps, funding_bps_per_day, borrow_bps_per_year, side };
}

/**
 * Net return of each interval for a signal. The position over interval j (close j to close j+1) is the signal at
 * the end of bar j-1. Each change of position pays fee plus slippage; a held position pays funding per day (a
 * positive number is a cost to a long and a credit to a short) and, when short, borrow per year. Also returned:
 * `moves`, the traded series' own return of each interval signed for the side, and `carry`, what holding it costs.
 */
export function returns(bars, signal, costs) {
  const n = bars.length - 1, r = new Array(n).fill(0), pos = new Array(n).fill(0), moves = new Array(n).fill(0), carry = new Array(n).fill(0), sign = costs.side === 'short' ? -1 : 1, perChange = (costs.fee_bps + costs.slippage_bps) / 1e4;
  for (let j = 0; j < n; j += 1) {
    pos[j] = j >= 1 && signal[j - 1] === true ? 1 : 0;
    const days = (bars[j + 1].time - bars[j].time) / DAY;
    moves[j] = bars[j].close ? sign * (bars[j + 1].close / bars[j].close - 1) : 0;
    carry[j] = sign * costs.funding_bps_per_day / 1e4 * days + (sign < 0 ? costs.borrow_bps_per_year / 1e4 * days / 365.25 : 0);
    if (pos[j]) r[j] = moves[j] - carry[j];
    if (pos[j] !== (j ? pos[j - 1] : 0)) r[j] -= perChange;
  }
  return { r, pos, moves, carry, perChange };
}

/** The measures of one set of intervals (indexes into r and pos, in order). A trade is counted where it starts. */
export function kpis(bars, r, pos, set) {
  if (!set.length) return null;
  let equity = 1, peak = 1, drawdown = 0, active = 0, seconds = 0, trades = 0, wins = 0, open = null, held = 0;
  const xs = [];
  const close = () => { if (open !== null) { if (open.value > 1) wins += 1; held += open.bars; open = null; } };
  for (let k = 0; k < set.length; k += 1) {
    const j = set[k], inPos = pos[j] === 1, joined = k > 0 && set[k - 1] === j - 1;
    equity *= 1 + r[j]; peak = Math.max(peak, equity); drawdown = Math.min(drawdown, equity / peak - 1); xs.push(r[j]); seconds += bars[j + 1].time - bars[j].time;
    if (inPos) { active += 1; if (open === null || !joined) { close(); trades += 1; open = { value: 1, bars: 0 }; } open.value *= 1 + r[j]; open.bars += 1; } else if (open !== null) { open.value *= 1 + r[j]; close(); }
  }
  close();
  const years = seconds / YEAR, sd = stdev(xs), perYear = years > 0 ? xs.length / years : null;
  return { bars: set.length, total_return_pct: round((equity - 1) * 100, 2), return_per_year_pct: years > 0 && equity > 0 ? round((equity ** (1 / years) - 1) * 100, 2) : null, sharpe: sd && perYear ? round(mean(xs) / sd * Math.sqrt(perYear), 2) : null,
    max_drawdown_pct: round(drawdown * 100, 2), trades, hit_rate: trades ? round(wins / trades, 3) : null, average_hold_bars: trades ? round(held / trades, 1) : null, pct_time_active: round(active / set.length * 100, 1) };
}
/** Holding the traded series over the same intervals: always in, no costs. */
export function buyAndHold(bars, set, side = 'long') {
  const sign = side === 'short' ? -1 : 1, r = bars.slice(1).map((b, j) => (bars[j].close ? sign * (b.close / bars[j].close - 1) : 0)), k = kpis(bars, r, r.map(() => 1), set);
  return { total_return_pct: k.total_return_pct, return_per_year_pct: k.return_per_year_pct, sharpe: k.sharpe, max_drawdown_pct: k.max_drawdown_pct };
}

/** The id of a candidate: the rule, the settings that change its numbers, the data it was judged on and the code version. */
export function candidateId({ conditions, traded, costs, hashes }) {
  const body = JSON.stringify([FINDER_VERSION, traded, conditions.map(c => [c.series, c.transform, c.window, c.fast ?? null, c.op, c.value, ...(c.changes ? [c.changes] : [])]), [costs.side, costs.fee_bps, costs.slippage_bps, costs.funding_bps_per_day, costs.borrow_bps_per_year], [...hashes].sort()]);
  return `cand_${createHash('sha256').update(body).digest('hex').slice(0, 16)}`;
}

/** What a candidate has to show to clear the checks. Clearing them does not make it a strategy. */
export const CHECKS = Object.freeze({ deflated_sharpe_at_least: 0.95, random_entry_percentile_at_least: 0.95, sharpe_interval_low_above: 0 });
/**
 * The guardrail numbers of one rule. The deflated Sharpe uses every bar the search saw (training and validation), the
 * number of rules tried and how much their Sharpes varied over those bars. The interval and the random-entry
 * percentile use the final window. `seed` fixes the random draws, so the same candidate always gets the same numbers.
 */
export function guard({ bars, r, pos, moves, carry, perChange }, used, { trials = 1, variance = null, seed = 1 } = {}) {
  const pick = (xs, set) => set.map(j => xs[j]), deflated = deflatedSharpe(pick(r, [...used.train, ...used.validation]), { trials, variance }), final = pick(r, used.test), m = moments(final);
  const years = used.test.reduce((a, j) => a + bars[j + 1].time - bars[j].time, 0) / YEAR, interval = m && years > 0 ? bootstrapSharpe(final, { perYear: final.length / years, random: seeded(seed) }) : null;
  const chance = m ? randomEntry(pick(pos, used.test), pick(moves, used.test), { sharpe: m.sharpe, perChange, carry: pick(carry, used.test), random: seeded((seed ^ 0x9e3779b9) >>> 0) }) : null;
  const out = { deflated_sharpe: deflated ? round(deflated.value, 3) : null, sharpe_ci95: interval ? [round(interval.low, 2), round(interval.high, 2)] : null, random_entry_percentile: chance ? round(chance.percentile, 3) : null };
  return { ...out, clears_checks: out.deflated_sharpe !== null && out.deflated_sharpe >= CHECKS.deflated_sharpe_at_least && out.sharpe_ci95 !== null && out.sharpe_ci95[0] > CHECKS.sharpe_interval_low_above && out.random_entry_percentile !== null && out.random_entry_percentile >= CHECKS.random_entry_percentile_at_least };
}

/** One rule judged on the three windows, with whether it fires on the latest bar. */
export function judge(frame, conditions, costs, split) {
  const signal = frame.signal(conditions), run = returns(frame.bars, signal, costs);
  return { signal, ...run, bars: frame.bars, train: kpis(frame.bars, run.r, run.pos, split.train), validation: kpis(frame.bars, run.r, run.pos, split.validation), test: kpis(frame.bars, run.r, run.pos, split.test), firing_today: signal.at(-1) === true };
}

/**
 * Search one- and two-condition rules. Thresholds are quantiles of the training window. A rule must trade at least
 * `min_trades` times in training and make money there; rules are then ranked on the validation window. The final window is not read
 * here except to report the rules that are shown. Every rule judged is counted in `trials`. Rules that nearly
 * repeat a better one (families) are folded into it, so `top` families are returned, each by its best member.
 * `cleaning` 'drop' judges every rule on the bars where every searched series has a value; 'keep' uses all bars and
 * treats a missing value as the rule not firing.
 */
export function search(frame, { series = [null], transforms = Object.keys(TRANSFORMS), window = 30, objective = 'sharpe', top = 5, min_trades = 5, cleaning = 'drop', costs, split }) {
  if (!OBJECTIVES.includes(objective)) throw new Error(`objective must be one of ${OBJECTIVES.join(', ')}`);
  if (!['drop', 'keep'].includes(cleaning)) throw new Error('cleaning must be drop or keep');
  const shells = [];
  for (const s of series) for (const t of transforms) shells.push(checkCondition({ series: s, transform: t, window, op: '>', value: 0 }));
  const columns = shells.map(c => frame.column(c));
  // Bars where every searched column has a value. Under 'drop' only these train, validate and test the rules.
  const complete = frame.bars.map((_, i) => columns.every(col => col[i] !== null)), keepSet = set => (cleaning === 'drop' ? set.filter(j => j >= 1 && complete[j - 1]) : set);
  const used = { train: keepSet(split.train), validation: keepSet(split.validation), test: keepSet(split.test) };
  if (used.train.length < 40 || used.validation.length < 20 || used.test.length < 20) throw new Error(`after cleaning, ${used.train.length} training, ${used.validation.length} validation and ${used.test.length} final bars are left; the search needs at least 40, 20 and 20. Use fewer series, a shorter window or cleaning "keep".`);
  const value = k => (objective === 'sharpe' ? k?.sharpe : k?.total_return_pct), seen = [...used.train, ...used.validation];
  const evaluate = conditions => {
    const signal = frame.signal(conditions), run = returns(frame.bars, signal, costs), train = kpis(frame.bars, run.r, run.pos, used.train), validation = kpis(frame.bars, run.r, run.pos, used.validation), fits = train.trades >= min_trades && value(train) > 0;   // a rule that lost money in training is not a candidate, whatever validation says
    return { conditions, signal, run, train, validation, fit: fits ? value(train) : -Infinity, score: fits && validation.trades >= 1 && Number.isFinite(value(validation)) ? value(validation) : -Infinity, picked: moments(seen.map(j => run.r[j]))?.sharpe ?? null };
  };
  const singles = [], spread = new Map();
  shells.forEach((shell, k) => {
    const values = used.train.map(j => columns[k][j - 1]).filter(Number.isFinite).sort((a, b) => a - b);
    if (values.length < 40) return;
    const m = values.reduce((a, b) => a + b, 0) / values.length; spread.set(columnKey(shell), Math.sqrt(values.reduce((a, x) => a + (x - m) ** 2, 0) / (values.length - 1)));
    for (const q of [0.1, 0.2, 0.3, 0.7, 0.8, 0.9]) singles.push(evaluate([{ ...shell, op: q < 0.5 ? '<=' : '>', value: values[Math.floor(q * (values.length - 1))] }]));
  });
  const text = c => describeConditions(c.conditions), byFit = (a, b) => b.fit - a.fit || text(a).localeCompare(text(b)), byScore = (a, b) => b.score - a.score || text(a).localeCompare(text(b));
  const best = singles.filter(s => s.fit > -Infinity).sort(byFit).slice(0, 12), pairs = [];
  for (let i = 0; i < best.length; i += 1) for (let j = i + 1; j < best.length; j += 1) if (columnKey(best[i].conditions[0]) !== columnKey(best[j].conditions[0])) pairs.push(evaluate([best[i].conditions[0], best[j].conditions[0]]));
  const all = [...singles, ...pairs], ranked = all.filter(c => c.score > -Infinity).sort(byScore);
  // How much the per-bar Sharpe varied across every rule tried, over the bars the search saw: the deflated Sharpe needs it.
  const picked = all.map(c => c.picked).filter(Number.isFinite), pm = picked.length ? picked.reduce((a, b) => a + b, 0) / picked.length : 0, variance = picked.length > 1 ? picked.reduce((a, x) => a + (x - pm) ** 2, 0) / (picked.length - 1) : null;
  const parts = c => [...c.conditions].sort((a, b) => `${columnKey(a)}${a.op}`.localeCompare(`${columnKey(b)}${b.op}`));
  const grouped = families(ranked.slice(0, 60).map(c => ({ candidate: c, key: parts(c).map(x => `${columnKey(x)}${x.op}`).join('&'), values: parts(c).map(x => x.value), spreads: parts(c).map(x => spread.get(columnKey(x)) ?? 0), positions: seen.map(j => c.run.pos[j]) })));
  return { trials: all.length, singles: singles.length, pairs: pairs.length, eligible: ranked.length, families: grouped.length, trial_sharpe_variance: variance, min_trades, cleaning,
    dropped_bars: cleaning === 'drop' ? split.train.length + split.validation.length + split.test.length - used.train.length - used.validation.length - used.test.length : 0, used,
    candidates: grouped.slice(0, Math.min(Math.max(top, 1), 10)).map(f => { const c = f.leader.candidate;
      return { conditions: c.conditions, train: c.train, validation: c.validation, test: kpis(frame.bars, c.run.r, c.run.pos, used.test), firing_today: c.signal.at(-1) === true, run: { bars: frame.bars, ...c.run }, family: { members: f.members.length, also: f.members.slice(1, 4).map(m => m.candidate.conditions) } }; }) };
}

/** An equity curve against holding, at most `points` rows: equity starts at 1 where the set starts. */
// 250 points: the chat's chart opens on the last 250 observations, so the whole period is on screen without choosing a longer history.
export function curve(bars, r, set, side = 'long', points = 250) {
  const sign = side === 'short' ? -1 : 1, rows = [{ time: bars[set[0]].time, equity: 1, buy_hold: 1 }];
  let equity = 1, hold = 1;
  for (const j of set) { equity *= 1 + r[j]; hold *= 1 + (bars[j].close ? sign * (bars[j + 1].close / bars[j].close - 1) : 0); rows.push({ time: bars[j + 1].time, equity: round(equity, 5), buy_hold: round(hold, 5) }); }
  if (rows.length <= points) return rows;
  const step = (rows.length - 1) / (points - 1);
  return Array.from({ length: points }, (_, k) => rows[Math.round(k * step)]);
}
