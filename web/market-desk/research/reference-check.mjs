// Reference check (owner, 2026-11-12): a series the chat computes itself is compared with a trusted outside series of
// the same quantity, the way a home-built risk model is checked against a commercial one: correlation (rho) and
// tracking error (TE, the standard deviation of the differences, in the series' own units) over the timestamps both
// share. Thresholds are fixed here, before any result is seen; a series below them is marked unverified. The result is
// stored with the evidence row. Pure.

/** Thresholds per series, set ahead of time. realized_vol: measured 2026-11-12 at rho 0.994, TE 0.36 vol points. */
export const REFERENCE_THRESHOLDS = Object.freeze({
  realized_vol: Object.freeze({ min_rho: 0.95, max_te: 2, min_overlap: 48, unit: 'vol points' }),
  // Factor proxies vs Fama-French (set 2026-11-12 before measuring): the market ETF should track Mkt-RF closely; ETF
  // style spreads track the academic long-short factors only loosely. TE in annualized percent.
  factor_market: Object.freeze({ min_rho: 0.95, max_te: 4, min_overlap: 120, unit: 'annualized %' }),
  factor_size: Object.freeze({ min_rho: 0.6, max_te: 12, min_overlap: 120, unit: 'annualized %' }),
  factor_value: Object.freeze({ min_rho: 0.6, max_te: 12, min_overlap: 120, unit: 'annualized %' }),
  factor_momentum: Object.freeze({ min_rho: 0.6, max_te: 12, min_overlap: 120, unit: 'annualized %' }),
});

const round = (v, d) => (Number.isFinite(v) ? Math.round(v * 10 ** d) / 10 ** d : null);

/** ours and reference: [[timestamp_ms, value]]. Compared only where both have a value at the same timestamp. */
export function referenceCheck({ series, ours, reference, referenceSource, thresholds = REFERENCE_THRESHOLDS[series] }) {
  if (!thresholds) throw new Error(`No reference thresholds set for ${series}`);
  const ref = new Map((reference ?? []).filter(([t, v]) => Number.isFinite(t) && Number.isFinite(v)).map(([t, v]) => [t, v]));
  const pairs = (ours ?? []).filter(([t, v]) => Number.isFinite(v) && ref.has(t)).map(([t, v]) => [v, ref.get(t)]);
  const base = { series, reference: referenceSource, n: pairs.length, thresholds: { min_rho: thresholds.min_rho, max_te: thresholds.max_te, unit: thresholds.unit } };
  if (pairs.length < thresholds.min_overlap) return { ...base, status: 'not_checked', reason: `${pairs.length} shared points, fewer than ${thresholds.min_overlap}` };
  const n = pairs.length, ma = pairs.reduce((s, p) => s + p[0], 0) / n, mb = pairs.reduce((s, p) => s + p[1], 0) / n;
  let sab = 0, saa = 0, sbb = 0;
  for (const [a, b] of pairs) { sab += (a - ma) * (b - mb); saa += (a - ma) ** 2; sbb += (b - mb) ** 2; }
  const rho = saa > 0 && sbb > 0 ? sab / Math.sqrt(saa * sbb) : NaN, diffs = pairs.map(([a, b]) => a - b), gap = diffs.reduce((s, d) => s + d, 0) / n;
  const te = Math.sqrt(diffs.reduce((s, d) => s + (d - gap) ** 2, 0) / (n - 1));
  const pass = Number.isFinite(rho) && rho >= thresholds.min_rho && te <= thresholds.max_te;
  return { ...base, rho: round(rho, 3), te: round(te, 2), mean_gap: round(gap, 2), status: pass ? 'pass' : 'fail' };
}
