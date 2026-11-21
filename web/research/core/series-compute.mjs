// Series computations (2026-11-08): pure functions over rows {time, close} oldest first. Features at bar i use only
// closes up to i; outcomes look forward from i. Every study splits by time (first 70% train, last 30% holdout) and
// says how many rules it tried, so a lucky rule reads as one of many.
const round = (v, d = 4) => (Number.isFinite(v) ? Math.round(v * 10 ** d) / 10 ** d : null);
const mean = xs => (xs.length ? xs.reduce((a, b) => a + b, 0) / xs.length : null);
const median = xs => { const s = [...xs].sort((a, b) => a - b); return s.length ? (s.length % 2 ? s[(s.length - 1) / 2] : (s[s.length / 2 - 1] + s[s.length / 2]) / 2) : null; };
const stdev = xs => { const m = mean(xs); return xs.length > 1 ? Math.sqrt(xs.reduce((a, x) => a + (x - m) ** 2, 0) / (xs.length - 1)) : null; };
export const FEATURES = Object.freeze({ ret_1: 'return over 1 bar, %', ret_5: 'return over 5 bars, %', ret_20: 'return over 20 bars, %', vol_20: 'stdev of 1-bar returns over 20 bars, %', dist_ma_20: 'close vs its 20-bar mean, %', dist_ma_50: 'close vs its 50-bar mean, %', rsi_14: 'RSI over 14 bars', drawdown_60: 'close vs its 60-bar high, %' });
export const MIN_ROWS = 120;

export function features(rows) {
  const c = rows.map(r => r.close), out = [];
  const pct = (a, b) => (b ? (a / b - 1) * 100 : null);
  for (let i = 0; i < c.length; i += 1) {
    const f = { time: rows[i].time };
    f.ret_1 = i >= 1 ? pct(c[i], c[i - 1]) : null;
    f.ret_5 = i >= 5 ? pct(c[i], c[i - 5]) : null;
    f.ret_20 = i >= 20 ? pct(c[i], c[i - 20]) : null;
    f.vol_20 = i >= 20 ? stdev(c.slice(i - 19, i + 1).map((x, k) => pct(x, c[i - 20 + k]))) : null;
    f.dist_ma_20 = i >= 19 ? pct(c[i], mean(c.slice(i - 19, i + 1))) : null;
    f.dist_ma_50 = i >= 49 ? pct(c[i], mean(c.slice(i - 49, i + 1))) : null;
    if (i >= 14) { let up = 0, down = 0; for (let k = i - 13; k <= i; k += 1) { const d = c[k] - c[k - 1]; if (d > 0) up += d; else down -= d; } f.rsi_14 = up + down ? 100 * up / (up + down) : 50; } else f.rsi_14 = null;
    f.drawdown_60 = i >= 59 ? pct(c[i], Math.max(...c.slice(i - 59, i + 1))) : null;
    out.push(f);
  }
  return out;
}
export const forward = (rows, h) => rows.map((r, i) => (i + h < rows.length && rows[i].close ? (rows[i + h].close / rows[i].close - 1) * 100 : null));

export function checkRule(rule) {
  const conds = Array.isArray(rule) ? rule : rule?.conditions;
  if (!Array.isArray(conds) || conds.length < 1 || conds.length > 2) throw new Error('a rule has one or two conditions');
  for (const c of conds) {
    if (!(c.feature in FEATURES)) throw new Error(`feature must be one of ${Object.keys(FEATURES).join(', ')}`);
    if (!['<=', '>'].includes(c.op)) throw new Error('op must be <= or >');
    if (!Number.isFinite(c.value)) throw new Error('value must be a finite number');
  }
  return conds.map(c => ({ feature: c.feature, op: c.op, value: c.value }));
}
export const fires = (f, conds) => conds.every(c => Number.isFinite(f[c.feature]) && (c.op === '<=' ? f[c.feature] <= c.value : f[c.feature] > c.value));
export const describeRule = conds => conds.map(c => `${c.feature} ${c.op} ${round(c.value, 3)}`).join(' and ');

const success = (x, threshold, direction) => (direction === 'down' ? x < -threshold : x > threshold);
function stats(outcomes, threshold, direction) {
  const xs = outcomes.filter(Number.isFinite);
  return { n: xs.length, hit_rate: xs.length ? round(xs.filter(x => success(x, threshold, direction)).length / xs.length) : null, mean_pct: round(mean(xs), 3), median_pct: round(median(xs), 3) };
}
const splitAt = n => Math.floor(n * 0.7);

// Standard normal CDF (Abramowitz-Stegun 7.1.26) and its inverse (Acklam), for the deflated Sharpe ratio.
const ncdf = x => { const t = 1 / (1 + 0.3275911 * Math.abs(x) / Math.SQRT2), e = t * (0.254829592 + t * (-0.284496736 + t * (1.421413741 + t * (-1.453152027 + t * 1.061405429)))) * Math.exp(-x * x / 2); return x >= 0 ? 1 - e / 2 : e / 2; };
const poly = (cs, x) => cs.reduce((a, c) => a * x + c, 0);
function ninv(p) {
  const tail = q => poly([-7.784894002430293e-3, -3.223964580411365e-1, -2.400758277161838, -2.549732539343734, 4.374664141464968, 2.938163982698783], q) / poly([7.784695709041462e-3, 3.224671290700398e-1, 2.445134137142996, 3.754408661907416, 1], q);
  if (p < 0.02425) return tail(Math.sqrt(-2 * Math.log(p)));
  if (p > 0.97575) return -tail(Math.sqrt(-2 * Math.log(1 - p)));
  const q = p - 0.5, r = q * q;
  return q * poly([-3.969683028665376e1, 2.209460984245205e2, -2.759285104469687e2, 1.383577518672690e2, -3.066479806614716e1, 2.506628277459239], r) / poly([-5.447609879822406e1, 1.615858368580409e2, -1.556989798598866e2, 6.680131188771972e1, -1.328068155288572e1, 1], r);
}
/** Deflated Sharpe ratio (Bailey and López de Prado, 2014): the probability that a per-period Sharpe measured on
 *  `n` returns with this skew and raw kurtosis beats the best Sharpe expected from `trials` tries of pure noise,
 *  whose Sharpes vary across tries with `variance`. Returns that benchmark too. */
export function deflatedSharpe({ sharpe, n, skew = 0, kurt = 3, trials, variance }) {
  const g = 0.5772156649, expectedMax = trials > 1 && variance > 0 ? Math.sqrt(variance) * ((1 - g) * ninv(1 - 1 / trials) + g * ninv(1 - 1 / (trials * Math.E))) : 0;
  const spread = 1 - skew * sharpe + (kurt - 1) / 4 * sharpe ** 2;
  return { expected_max_sharpe: expectedMax, probability: Number.isFinite(sharpe) && n > 1 && spread > 0 ? ncdf((sharpe - expectedMax) * Math.sqrt(n - 1) / Math.sqrt(spread)) : null };
}
// Sharpe of the outcomes where a rule fires, taking one outcome per `horizon` bars so samples do not overlap.
function fireSharpe(f, fwd, conds, to, horizon, sign) {
  const xs = [];
  for (let i = 0; i < to; ) if (Number.isFinite(fwd[i]) && fires(f[i], conds)) { xs.push(sign * fwd[i]); i += horizon; } else i += 1;
  const m = mean(xs), s = stdev(xs);
  if (!(s > 0)) return { n: xs.length, sharpe: null };
  const z = xs.map(x => (x - m) / s);
  return { n: xs.length, sharpe: m / s, skew: mean(z.map(v => v ** 3)), kurt: mean(z.map(v => v ** 4)) };
}

export function labelStats(rows, { horizon = 5, threshold_pct = 0, direction = 'up' } = {}) {
  const fwd = forward(rows, horizon), cut = splitAt(rows.length);
  return { horizon, threshold_pct, direction, all: stats(fwd, threshold_pct, direction), train: stats(fwd.slice(0, cut), threshold_pct, direction), holdout: stats(fwd.slice(cut), threshold_pct, direction) };
}

export function scoreRule(rows, { rule, horizon = 5, threshold_pct = 0, direction = 'up' } = {}) {
  const conds = checkRule(rule), f = features(rows), fwd = forward(rows, horizon), cut = splitAt(rows.length);
  const part = (from, to) => {
    const base = stats(fwd.slice(from, to), threshold_pct, direction), hit = stats(fwd.slice(from, to).filter((_, k) => fires(f[from + k], conds)), threshold_pct, direction);
    return { ...hit, base_rate: base.hit_rate, base_mean_pct: base.mean_pct, lift: hit.hit_rate !== null && base.hit_rate ? round(hit.hit_rate / base.hit_rate, 3) : null };
  };
  return { rule: conds, text: describeRule(conds), horizon, threshold_pct, direction, train: part(0, cut), holdout: part(cut, rows.length), firing_now: fires(f.at(-1), conds), split_time: rows[cut]?.time ?? null };
}

/** One- and two-condition threshold rules over the features, ranked on train, reported on holdout. */
export function ruleSearch(rows, { horizon = 5, threshold_pct = 0, direction = 'up', top = 5 } = {}) {
  const f = features(rows), cut = splitAt(rows.length), minFires = Math.max(15, Math.floor(cut * 0.05)), singles = [];
  for (const feature of Object.keys(FEATURES)) {
    const vals = f.slice(0, cut).map(x => x[feature]).filter(Number.isFinite).sort((a, b) => a - b);
    if (vals.length < 50) continue;
    for (const q of [0.1, 0.2, 0.3, 0.7, 0.8, 0.9]) { const value = vals[Math.floor(q * (vals.length - 1))]; singles.push([{ feature, op: q < 0.5 ? '<=' : '>', value }]); }
  }
  const score = conds => scoreRule(rows, { rule: conds, horizon, threshold_pct, direction });
  const rank = r => (r.train.n >= minFires && Number.isFinite(r.train.lift) ? r.train.lift : -1);
  const scoredSingles = singles.map(score).sort((a, b) => rank(b) - rank(a));
  const pairs = [];
  const best = scoredSingles.slice(0, 12);
  for (let i = 0; i < best.length; i += 1) for (let j = i + 1; j < best.length; j += 1) if (best[i].rule[0].feature !== best[j].rule[0].feature) pairs.push(score([best[i].rule[0], best[j].rule[0]]));
  const all = [...scoredSingles, ...pairs].filter(r => r.train.n >= minFires).sort((a, b) => rank(b) - rank(a));
  // Deflate each shown rule's train Sharpe by every rule tried. The noise spread is 1/(n-1), what a Sharpe estimate
  // varies by when nothing is there; the spread across tried rules would grow with any real signal they share.
  const fwd = forward(rows, horizon), trainEnd = Math.max(0, cut - horizon), sign = direction === 'down' ? -1 : 1, trials = singles.length + pairs.length;
  const shown = all.slice(0, Math.min(Math.max(top, 1), 10)).map(r => {
    const s = fireSharpe(f, fwd, r.rule, trainEnd, horizon, sign), d = deflatedSharpe({ ...s, trials, variance: s.n > 1 ? 1 / (s.n - 1) : 0 });
    return { ...r, train_sharpe: round(s.sharpe, 3), train_trades: s.n, noise_best_sharpe: round(d.expected_max_sharpe, 3), deflated_sharpe: round(d.probability, 3) };
  });
  return { horizon, threshold_pct, direction, trials, min_train_fires: minFires, base: labelStats(rows, { horizon, threshold_pct, direction }), rules: shown };
}

/** Enter at the next bar's close after a signal, hold `hold` bars, no overlap; fees per side in basis points. */
export function backtest(rows, { rule, hold = 5, fee_bps = 10, side = 'long' } = {}) {
  const conds = checkRule(rule), f = features(rows), trades = [], sign = side === 'short' ? -1 : 1;
  for (let i = 0; i + 1 + hold < rows.length; ) {
    if (!fires(f[i], conds)) { i += 1; continue; }
    const entry = rows[i + 1].close, exit = rows[i + 1 + hold].close, gross = sign * (exit / entry - 1);
    trades.push({ signal_time: rows[i].time, entry_time: rows[i + 1].time, exit_time: rows[i + 1 + hold].time, entry, exit, return_pct: round((gross - 2 * fee_bps / 1e4) * 100, 3) });
    i += 1 + hold;
  }
  let equity = 1, peak = 1, maxDd = 0;
  const curve = [{ time: rows[0].time, equity: 1 }];
  for (const t of trades) { equity *= 1 + t.return_pct / 100; peak = Math.max(peak, equity); maxDd = Math.min(maxDd, equity / peak - 1); curve.push({ time: t.exit_time, equity: round(equity, 5) }); }
  const years = (rows.at(-1).time - rows[0].time) / (365.25 * 86400), hodl = rows.at(-1).close / rows[0].close;
  const rets = trades.map(t => t.return_pct);
  return { rule: conds, text: describeRule(conds), side, hold, fee_bps, trades: trades.length, win_rate: trades.length ? round(trades.filter(t => t.return_pct > 0).length / trades.length) : null, mean_trade_pct: round(mean(rets), 3),
    total_return_pct: round((equity - 1) * 100, 2), cagr_pct: years > 0 ? round((equity ** (1 / years) - 1) * 100, 2) : null, max_drawdown_pct: round(maxDd * 100, 2), exposure: round(trades.length * hold / rows.length, 3),
    buy_hold_return_pct: round((hodl - 1) * 100, 2), buy_hold_cagr_pct: years > 0 ? round((hodl ** (1 / years) - 1) * 100, 2) : null, curve, recent_trades: trades.slice(-10).reverse() };
}

/** Trend (close above or below its 50-bar mean) by volatility (20-bar vol above or below its median). */
export function regimes(rows, { horizon = 5 } = {}) {
  const f = features(rows), fwd = forward(rows, horizon), vols = f.map(x => x.vol_20).filter(Number.isFinite), cutoff = median(vols);
  const label = x => (Number.isFinite(x.dist_ma_50) && Number.isFinite(x.vol_20) ? `${x.dist_ma_50 > 0 ? 'uptrend' : 'downtrend'}, ${x.vol_20 > cutoff ? 'high vol' : 'low vol'}` : null);
  const groups = new Map();
  f.forEach((x, i) => { const l = label(x); if (!l) return; if (!groups.has(l)) groups.set(l, []); groups.get(l).push(fwd[i]); });
  const total = [...groups.values()].reduce((n, g) => n + g.length, 0);
  return { horizon, vol_cutoff_pct: round(cutoff, 3), current: label(f.at(-1)), regimes: [...groups.entries()].map(([name, xs]) => ({ name, share: round(xs.length / total, 3), ...stats(xs, 0, 'up') })).sort((a, b) => b.share - a.share) };
}

/** Correlation of 1-bar returns on shared timestamps (matched by day), rolling, beta and lead-lag. */
export function correlation(a, b, { window = 30 } = {}) {
  const day = t => Math.floor(t / 86400), mapB = new Map(b.map(r => [day(r.time), r.close])), shared = a.filter(r => mapB.has(day(r.time))).map(r => ({ time: r.time, a: r.close, b: mapB.get(day(r.time)) }));
  const ra = shared.slice(1).map((r, i) => Math.log(r.a / shared[i].a)), rb = shared.slice(1).map((r, i) => Math.log(r.b / shared[i].b));
  const corr = (x, y) => { const mx = mean(x), my = mean(y); let sxy = 0, sxx = 0, syy = 0; for (let i = 0; i < x.length; i += 1) { sxy += (x[i] - mx) * (y[i] - my); sxx += (x[i] - mx) ** 2; syy += (y[i] - my) ** 2; } return sxx && syy ? sxy / Math.sqrt(sxx * syy) : null; };
  const rolling = [];
  for (let i = window; i <= ra.length; i += 1) rolling.push({ time: shared[i].time, corr: round(corr(ra.slice(i - window, i), rb.slice(i - window, i)), 3) });
  const lags = [];
  for (let k = -5; k <= 5; k += 1) { const x = k >= 0 ? ra.slice(k) : ra.slice(0, ra.length + k), y = k >= 0 ? rb.slice(0, rb.length - k) : rb.slice(-k); lags.push({ lag: k, corr: round(corr(x, y), 3) }); }
  const vb = stdev(rb) ** 2;
  return { shared_points: shared.length, window, correlation: round(corr(ra, rb), 3), beta: vb ? round(corr(ra, rb) * stdev(ra) / stdev(rb), 3) : null, rolling, lead_lag: lags, latest_rolling: rolling.at(-1)?.corr ?? null };
}
