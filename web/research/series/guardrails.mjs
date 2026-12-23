// Guardrails for candidates (2026-11-18): the statistics that say how much of a candidate's Sharpe could be luck.
// None of them makes a candidate a strategy; they only say how weak or strong the evidence is. Pure arithmetic:
// the random draws come from a generator seeded by the caller, so the same candidate gives the same numbers.
//
//   deflatedSharpe   the chance the true Sharpe is above zero once the best of `trials` rules is expected to look
//                    good by luck (Bailey and López de Prado, 2014). Uses the returns it was selected on.
//   bootstrapSharpe  a 95% interval for the annualized Sharpe from a circular block bootstrap of the bar returns,
//                    so runs of good or bad bars stay together.
//   randomEntry      where the candidate's Sharpe ranks among strategies that hold the same blocks of bars for the
//                    same lengths at random times, with the same costs: is the timing better than chance?
//   families         near-duplicate rules collapsed, so one idea is shown once.

const EULER = 0.5772156649015329;
const mean = xs => xs.reduce((a, b) => a + b, 0) / xs.length;

/** A small seeded generator (mulberry32): the same seed gives the same draws on every machine. */
export function seeded(seed) {
  let a = seed >>> 0;
  return () => { a = (a + 0x6D2B79F5) >>> 0; let t = a; t = Math.imul(t ^ (t >>> 15), t | 1); t ^= t + Math.imul(t ^ (t >>> 7), t | 61); return ((t ^ (t >>> 14)) >>> 0) / 4294967296; };
}
/** A 32-bit seed from a string such as a candidate id. */
export function seedOf(text) { let h = 2166136261; for (const c of String(text)) { h ^= c.codePointAt(0); h = Math.imul(h, 16777619); } return h >>> 0; }

/** The standard normal distribution function (Abramowitz and Stegun 26.2.17, error below 7.5e-8). */
export function normalCdf(x) {
  const t = 1 / (1 + 0.2316419 * Math.abs(x)), d = 0.3989422804014327 * Math.exp(-x * x / 2);
  const p = d * t * (0.319381530 + t * (-0.356563782 + t * (1.781477937 + t * (-1.821255978 + t * 1.330274429))));
  return x >= 0 ? 1 - p : p;
}
/** Its inverse (Acklam's rational approximation, relative error below 1.2e-9). */
export function normalInverse(p) {
  if (!(p > 0 && p < 1)) throw new Error('a probability strictly between 0 and 1 is needed');
  const a = [-39.69683028665376, 220.9460984245205, -275.9285104469687, 138.3577518672690, -30.66479806614716, 2.506628277459239], b = [-54.47609879822406, 161.5858368580409, -155.6989798598866, 66.80131188771972, -13.28068155288572];
  const c = [-0.007784894002430293, -0.3223964580411365, -2.400758277161838, -2.549732539343734, 4.374664141464968, 2.938163982698783], d = [0.007784695709041462, 0.3224671290700398, 2.445134137142996, 3.754408661907416];
  if (p < 0.02425) { const q = Math.sqrt(-2 * Math.log(p)); return (((((c[0] * q + c[1]) * q + c[2]) * q + c[3]) * q + c[4]) * q + c[5]) / ((((d[0] * q + d[1]) * q + d[2]) * q + d[3]) * q + 1); }
  if (p > 1 - 0.02425) return -normalInverse(1 - p);
  const q = p - 0.5, r = q * q;
  return (((((a[0] * r + a[1]) * r + a[2]) * r + a[3]) * r + a[4]) * r + a[5]) * q / (((((b[0] * r + b[1]) * r + b[2]) * r + b[3]) * r + b[4]) * r + 1);
}

/** Per-bar Sharpe (not annualized), skewness and kurtosis (3 for a normal) of a list of returns. */
export function moments(xs) {
  const n = xs.length;
  if (n < 3) return null;
  const m = mean(xs), dev = xs.map(x => x - m), m2 = dev.reduce((a, x) => a + x * x, 0) / n, sd = Math.sqrt(dev.reduce((a, x) => a + x * x, 0) / (n - 1));
  if (!(sd > 0)) return null;
  return { n, sharpe: m / sd, skew: dev.reduce((a, x) => a + x ** 3, 0) / n / m2 ** 1.5, kurtosis: dev.reduce((a, x) => a + x ** 4, 0) / n / m2 ** 2 };
}

/**
 * The Sharpe the luckiest of `trials` rules is expected to show when none has any edge. `variance` is the variance of
 * the per-bar Sharpe across the rules tried; when it is not known, the sampling variance of a Sharpe of zero over
 * `n` bars (1 / (n - 1)) stands in.
 */
export function expectedMaxSharpe({ trials, variance, n }) {
  if (!(trials > 1)) return 0;
  const v = Number.isFinite(variance) && variance > 0 ? variance : 1 / (n - 1);
  return Math.sqrt(v) * ((1 - EULER) * normalInverse(1 - 1 / trials) + EULER * normalInverse(1 - 1 / (trials * Math.E)));
}
/** The deflated Sharpe from a per-bar Sharpe and the shape of its returns: a probability from 0 to 1, or null when the formula has no value. */
export function deflatedFrom({ sharpe, n, skew, kurtosis, trials = 1, variance = null }) {
  const benchmark = expectedMaxSharpe({ trials, variance, n }), spread = 1 - skew * sharpe + (kurtosis - 1) / 4 * sharpe ** 2;
  if (!(spread > 0) || !(n > 2)) return null;
  return { value: normalCdf((sharpe - benchmark) * Math.sqrt(n - 1) / Math.sqrt(spread)), sharpe_per_bar: sharpe, benchmark_per_bar: benchmark, bars: n, trials, skew, kurtosis };
}
/**
 * The deflated Sharpe ratio of `returns` (per bar), given how many rules were tried and how much their Sharpes
 * varied. With one trial it is the probabilistic Sharpe ratio against zero.
 */
export function deflatedSharpe(returns, { trials = 1, variance = null } = {}) {
  const m = moments(returns);
  return m ? deflatedFrom({ ...m, trials, variance }) : null;
}

/** A 95% interval for the annualized Sharpe by circular block bootstrap. `perYear` is bars a year. */
export function bootstrapSharpe(returns, { perYear, random, resamples = 1000, block = null } = {}) {
  const n = returns.length, size = block ?? Math.max(2, Math.round(n ** (1 / 3)));
  if (n < 20 || !moments(returns)) return null;
  const draws = [];
  for (let b = 0; b < resamples; b += 1) {
    let sum = 0, squares = 0, count = 0;
    while (count < n) { const start = Math.floor(random() * n); for (let k = 0; k < size && count < n; k += 1) { const x = returns[(start + k) % n]; sum += x; squares += x * x; count += 1; } }
    const m = sum / n, variance = (squares - n * m * m) / (n - 1);
    if (variance > 0) draws.push(m / Math.sqrt(variance) * Math.sqrt(perYear));
  }
  if (draws.length < resamples / 2) return null;
  draws.sort((x, y) => x - y);
  const at = q => draws[Math.min(draws.length - 1, Math.max(0, Math.round(q * (draws.length - 1))))];
  return { low: at(0.025), high: at(0.975), resamples, block: size };
}

/** The blocks of bars a position series holds, as their lengths in order. */
export const holds = pos => { const out = []; let run = 0; for (const p of pos) { if (p) run += 1; else if (run) { out.push(run); run = 0; } } if (run) out.push(run); return out; };

/**
 * Where a Sharpe ranks among `draws` strategies that hold the same blocks at random times: the share of them it
 * equals or beats. `moves` are the traded series' bar returns for the window, already signed for the side;
 * `perChange` is the cost of entering or leaving; `carry` is the cost of each held bar.
 */
export function randomEntry(pos, moves, { sharpe, perChange = 0, carry = null, random, draws = 500 } = {}) {
  const n = pos.length, blocks = holds(pos), held = blocks.reduce((a, b) => a + b, 0), flat = n - held;
  if (!blocks.length || !flat || !Number.isFinite(sharpe)) return null;
  let beaten = 0, counted = 0;
  for (let d = 0; d < draws; d += 1) {
    const order = [...blocks];
    for (let i = order.length - 1; i > 0; i -= 1) { const j = Math.floor(random() * (i + 1)); [order[i], order[j]] = [order[j], order[i]]; }
    // The flat bars are split at random between the gaps before, between and after the blocks; inner gaps keep one bar so blocks stay apart.
    const spare = flat - (order.length - 1), cuts = Array.from({ length: order.length }, () => Math.floor(random() * (Math.max(spare, 0) + 1))).sort((x, y) => x - y);
    const xs = new Array(n).fill(0);
    let at = 0, previous = 0;
    order.forEach((length, k) => {
      at += cuts[k] - previous + (k ? 1 : 0); previous = cuts[k];
      for (let i = 0; i < length && at < n; i += 1, at += 1) xs[at] = moves[at] - (carry ? carry[at] : 0) - (i === 0 ? perChange : 0);
      if (at < n) xs[at] -= perChange;
    });
    const m = moments(xs);
    if (!m) continue;
    counted += 1;
    if (sharpe >= m.sharpe) beaten += 1;
  }
  return counted ? { percentile: beaten / counted, draws: counted, blocks: blocks.length } : null;
}

/** Pearson correlation of two position series over the same bars; two identical constant series count as 1. */
export function positionCorrelation(a, b) {
  const n = a.length, ma = mean(a), mb = mean(b);
  let sab = 0, saa = 0, sbb = 0;
  for (let i = 0; i < n; i += 1) { sab += (a[i] - ma) * (b[i] - mb); saa += (a[i] - ma) ** 2; sbb += (b[i] - mb) ** 2; }
  if (!saa || !sbb) return saa === sbb && ma === mb ? 1 : 0;
  return sab / Math.sqrt(saa * sbb);
}

/**
 * Collapse ranked rules into families. A rule joins the first family (best member first) whose leader it nearly
 * repeats: positions correlated above `correlation`, or the same transforms of the same series with every
 * threshold within `tolerance` of that column's spread. `items` are in rank order, each with `key` (the columns and
 * operators it uses), `values` (its thresholds, in key order), `spreads` (each column's spread) and `positions`.
 */
export function families(items, { correlation = 0.9, tolerance = 0.1 } = {}) {
  const out = [];
  for (const item of items) {
    const home = out.find(f => { const lead = f.leader;
      return positionCorrelation(lead.positions, item.positions) > correlation || (lead.key === item.key && item.values.every((v, k) => Math.abs(v - lead.values[k]) <= tolerance * (item.spreads[k] || 0)));
    });
    if (home) home.members.push(item); else out.push({ leader: item, members: [item] });
  }
  return out;
}
