// Hypothesis lifecycle (2026-11-08, after SPAR). Anything the desk keeps as a claim about what works (a flow trigger, a
// saved idea) carries a Beta-Bernoulli confidence over its attributed evidence only: it starts at 0.5 with nothing
// known, moves with each strategy-attributed hit or miss, and stays honest with few samples, which suits slow forward
// grading. Its status is computed, never asserted: tentative until enough attributed evidence clears or fails the base
// rate. The exploration score adds a bonus for little evidence, so new hypotheses get tested instead of the book
// freezing around early winners.
const Z80 = 1.2816;
export const schema = (props, required = []) => ({ type: 'object', properties: props, required, additionalProperties: false });
export const round = (v, d = 4) => (Number.isFinite(v) ? Math.round(v * 10 ** d) / 10 ** d : null);

/** Beta(1 + hits, 1 + misses): mean and an 80% interval (normal approximation, clamped to [0, 1]). */
export function betaConfidence(hits, n) {
  const a = 1 + hits, b = 1 + Math.max(n - hits, 0), mean = a / (a + b), sd = Math.sqrt(a * b / ((a + b) ** 2 * (a + b + 1)));
  return { mean: round(mean), lower: round(Math.max(0, mean - Z80 * sd)), upper: round(Math.min(1, mean + Z80 * sd)), n, hits };
}

/** Promoted once the interval clears the base rate on enough evidence; deprecated once it falls below it. */
export function lifecycleStatus({ hits, n, base = 0.5, minN = 10 }) {
  const c = betaConfidence(hits, n), b = Number.isFinite(base) ? base : 0.5;
  if (n >= minN && c.lower > b) return { ...c, base: round(b), status: 'promoted' };
  if (n >= minN && c.upper < b) return { ...c, base: round(b), status: 'deprecated' };
  return { ...c, base: round(b), status: 'tentative' };
}

/** Mean plus a bonus that shrinks with evidence (UCB): ranks what to test next. */
export function explorationScore({ hits, n, totalN, c = 0.5 }) {
  return round(betaConfidence(hits, n).mean + c * Math.sqrt(Math.log(Math.max(totalN, 1) + 1) / (n + 1)));
}
